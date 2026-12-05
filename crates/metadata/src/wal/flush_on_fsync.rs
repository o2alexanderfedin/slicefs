//! Flush-on-fsync WAL strategy: holds records in RAM; writes and syncs them
//! on an explicit flush (fsync, fsyncdir, commit). Past `BUFFER_CAP_BYTES`,
//! the held records go to the journal with no sync (#98).

use std::sync::Arc;

use storage_engine::BranchLog;

use super::buffered::BufferedLog;
use super::{WalCut, WalEntry, WalError, WalStrategy};

/// WAL that holds mutations in memory until `flush_and_sync` is called, or
/// until they pass `BUFFER_CAP_BYTES` (then they are written with no sync).
///
/// Suitable when the caller guarantees periodic explicit flushes (e.g., on fsync).
pub struct FlushOnFsyncWal {
    log: BufferedLog,
}

impl FlushOnFsyncWal {
    /// A `FlushOnFsyncWal` on the journal `log` of the branch.
    pub fn new(log: Arc<BranchLog>) -> Self {
        FlushOnFsyncWal { log: BufferedLog::new(log) }
    }

    /// Shutdown without flushing buffered entries (for testing: verify entries stay buffered).
    pub fn shutdown_without_flush(self) {
        // Drop without flushing: buffered entries are lost.
        drop(self);
    }

    /// Bytes of the records held in RAM (for tests).
    #[doc(hidden)]
    pub fn held_bytes(&self) -> usize {
        self.log.buffered_bytes()
    }
}

impl WalStrategy for FlushOnFsyncWal {
    fn cut(&self) -> Result<Option<WalCut>, WalError> {
        self.log.cut()
    }
    fn commit_head(&self, cut: &WalCut, cs: &chunk_store::ChunkStore, head: chunk_store::ObjectId, note: &[u8]) -> Result<(), WalError> {
        self.log.commit_head(cut, cs, head, note)
    }
    fn append(&self, entry: &WalEntry) -> Result<super::Lsn, WalError> {
        self.log.append(entry)
    }
    fn write_out(&self, upto: super::Lsn) -> Result<(), WalError> {
        self.log.write_out(upto)
    }

    fn flush_and_sync(&self) -> Result<(), WalError> {
        self.log.flush_and_sync()
    }

    fn shutdown(&self) -> Result<(), WalError> {
        self.flush_and_sync()
    }

    fn replayed(&self, upto: super::JournalLsn) {
        self.log.replayed(upto)
    }

    fn branch_log(&self) -> Option<&Arc<BranchLog>> {
        Some(self.log.branch_log())
    }
}
