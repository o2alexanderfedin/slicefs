//! Per-operation WAL strategy: each operation record is written into the
//! journal (one `append`, no disk sync) before the request returns, so a
//! completed request survives a crash of the daemon. The next
//! `flush_and_sync` (fsync, fsyncdir) or commit syncs the rest, so that it
//! also survives a power loss, as POSIX allows.

use std::sync::Arc;

use storage_engine::BranchLog;

use super::journal::JournalLog;
use super::{Lsn, WalCut, WalEntry, WalError, WalStrategy};

/// WAL that writes each record into the journal at once.
///
/// Operation records go into the journal with no sync; `flush_and_sync` or a
/// commit syncs them (see `log_mutation`).
pub struct PerOpWal {
    core: JournalLog,
}

impl PerOpWal {
    /// A `PerOpWal` on the journal `log` of the branch.
    pub fn new(log: Arc<BranchLog>) -> Self {
        PerOpWal { core: JournalLog::new(log, false) }
    }

    /// As `new`, but `append` of an `Op` record queues nothing: no request
    /// log (`--wal no-wal`). A commit still writes the head of the branch.
    pub fn without_ops(log: Arc<BranchLog>) -> Self {
        PerOpWal { core: JournalLog::new(log, true) }
    }
}

impl WalStrategy for PerOpWal {
    fn append(&self, entry: &WalEntry) -> Result<Lsn, WalError> {
        Ok(self.core.append(entry))
    }

    fn write_out(&self, upto: Lsn) -> Result<(), WalError> {
        self.core.write_out(upto)
    }

    fn cut(&self) -> Result<Option<WalCut>, WalError> {
        self.core.cut().map(Some)
    }

    fn commit_head(&self, cut: &WalCut, cs: &chunk_store::ChunkStore, head: chunk_store::ObjectId, note: &[u8]) -> Result<(), WalError> {
        self.core.commit_head(cut, cs, head, note)
    }

    fn log_mutation(&self, entry: &WalEntry) -> Result<(), WalError> {
        // Op records: into the journal at once, with no disk sync, so a crash
        // of the daemon does not lose a completed request. fsync, fsyncdir or
        // a commit makes it survive a power loss. A record of another type
        // would be synced here; `Op` is the only type now.
        let lsn = self.append(entry)?;
        self.write_out(lsn)?;
        if !matches!(entry, WalEntry::Op { .. }) {
            self.core.sync()?;
        }
        Ok(())
    }

    fn flush_and_sync(&self) -> Result<(), WalError> {
        self.core.sync()
    }

    fn shutdown(&self) -> Result<(), WalError> {
        self.flush_and_sync()
    }

    fn replayed(&self, upto: super::JournalLsn) {
        self.core.replayed(upto)
    }

    fn branch_log(&self) -> Option<&Arc<BranchLog>> {
        Some(self.core.log())
    }

    fn records_ops(&self) -> bool {
        !self.core.drops_ops()
    }
}
