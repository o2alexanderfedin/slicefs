//! The buffered write log shared by `FlushOnFsyncWal` and `PeriodicWal`.
//!
//! Records are held in RAM up to `BUFFER_CAP_BYTES` (#98). `flush_and_sync`
//! writes them to the journal and syncs it. When the held records pass the
//! cap, `write_out` writes them to the journal with no sync. Thus a crash
//! with no fsync can lose up to the last `BUFFER_CAP_BYTES` of records, and
//! the file of a large write can come back as a correct first part of its
//! data.

use std::sync::Arc;

use storage_engine::BranchLog;

use super::journal::JournalLog;
use super::{BUFFER_CAP_BYTES, Lsn, WalCut, WalEntry, WalError};

/// Records are held in RAM and written to the journal by `flush_and_sync`.
pub(crate) struct BufferedLog {
    core: JournalLog,
}

impl BufferedLog {
    pub(crate) fn new(log: Arc<BranchLog>) -> Self {
        BufferedLog { core: JournalLog::new(log, false) }
    }

    pub(crate) fn branch_log(&self) -> &Arc<BranchLog> {
        self.core.log()
    }

    /// Hold the record in RAM (memory only).
    pub(crate) fn append(&self, entry: &WalEntry) -> Result<Lsn, WalError> {
        Ok(self.core.append(entry))
    }

    /// When the held records pass `BUFFER_CAP_BYTES`, write them into the
    /// journal (no disk sync) and empty the RAM; else nothing.
    pub(crate) fn write_out(&self, _upto: Lsn) -> Result<(), WalError> {
        if self.core.held_bytes() <= BUFFER_CAP_BYTES {
            return Ok(());
        }
        self.core.drain()
    }

    /// Write the held records to the journal and sync it. Fails after a
    /// failed write or sync, until the next cut.
    pub(crate) fn flush_and_sync(&self) -> Result<(), WalError> {
        self.core.sync()
    }

    pub(crate) fn replayed(&self, upto: super::JournalLsn) {
        self.core.replayed(upto)
    }

    pub(crate) fn cut(&self) -> Result<Option<WalCut>, WalError> {
        self.core.cut().map(Some)
    }

    pub(crate) fn commit_head(
        &self,
        cut: &WalCut,
        cs: &chunk_store::ChunkStore,
        head: chunk_store::ObjectId,
        note: &[u8],
    ) -> Result<(), WalError> {
        self.core.commit_head(cut, cs, head, note)
    }

    /// Bytes of the records held in RAM (for tests).
    pub(crate) fn buffered_bytes(&self) -> usize {
        self.core.held_bytes()
    }
}
