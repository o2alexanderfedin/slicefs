//! The journal under every write-log strategy.
//!
//! One [`JournalLog`] holds the queue of records that were appended and not
//! yet written, and writes them to the journal of the branch
//! ([`BranchLog`]) in LSN order.
//!
//! Lock order: `writer`, then `pending`. `append` takes only `pending`, so it
//! never waits for a journal write (LOCK-04). `writer` is `Rank::Short`, below
//! `Rank::Store`: it is held across the calls of the journal, and no `Store`
//! lock is held when one is made (INT-06; the debug check runs before each
//! call). `pending` is `Rank::Store`: memory only.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chunk_store::lock_stats::Site;
use chunk_store::sync::{assert_none_at_least, Mutex, Rank};
use storage_engine::{BranchLog, BranchRecord};

use super::{JournalLsn, Lsn, WalCut, WalEntry, WalError};

/// Records appended and not yet written, in LSN order.
#[derive(Default)]
struct Pending {
    /// The last LSN given out (the first record gets 1).
    last: u64,
    records: Vec<BranchRecord>,
    /// The bytes of `records`, with the frame that the journal adds.
    bytes: usize,
}

/// What the writer has done. Changed only under `writer`.
#[derive(Default)]
struct Written {
    /// The highest LSN that a write-out took out of the queue (written, or
    /// lost on an error).
    done: u64,
    /// The journal position of the last record that was written.
    last: Option<JournalLsn>,
}

fn write_failed() -> WalError {
    WalError::Io(io::Error::other(
        "an earlier write-log write or sync failed; nothing is durable until the next commit",
    ))
}

/// The write-log error of a failed head write (`ChunkStore::commit_branch`).
/// The store error stays inside the `io::Error` (review CR-01 of Phase 71):
/// a busy flush of the head write stays busy for `chunk_store::is_store_busy`,
/// so the commit maps it to `MetaError::Busy` (`store::head_err`).
pub(crate) fn head_write_err(e: chunk_store::Error) -> WalError {
    WalError::Io(io::Error::other(e))
}

/// The bytes that a record takes in the journal: its own, and the frame.
fn framed(record: &[u8]) -> usize {
    record.len() + 16
}

pub(crate) struct JournalLog {
    log: Arc<BranchLog>,
    pending: Mutex<Pending>,
    writer: Mutex<Written>,
    /// A write or sync failed: the records of that write-out are lost. Until
    /// the next cut (a commit puts them into its head), fsync fails and new
    /// records are not kept. A journal that failed to sync stays broken, and
    /// every call that changes it fails until the next open: this flag is set
    /// again at once.
    failed: AtomicBool,
    /// `append` of an `Op` record queues nothing (the no-wal strategy).
    drop_ops: bool,
}

impl JournalLog {
    pub(crate) fn new(log: Arc<BranchLog>, drop_ops: bool) -> Self {
        // The locks are timed on the clock of the store of the branch.
        let clock = log.clock();
        JournalLog {
            log,
            pending: Mutex::new(Rank::Store, Pending::default()).timed(Site::WalPending, &clock),
            writer: Mutex::new(Rank::Short, Written::default()).timed(Site::WalWriter, &clock),
            failed: AtomicBool::new(false),
            drop_ops,
        }
    }

    pub(crate) fn log(&self) -> &Arc<BranchLog> {
        &self.log
    }

    /// True when `append` of an `Op` record queues nothing (no-wal).
    pub(crate) fn drops_ops(&self) -> bool {
        self.drop_ops
    }

    /// Hold the record in RAM (memory only). After a failed write, the record
    /// is not kept: every fsync fails until the next commit puts the state
    /// into a head.
    pub(crate) fn append(&self, entry: &WalEntry) -> Lsn {
        if self.drop_ops && matches!(entry, WalEntry::Op { .. }) {
            return Lsn(0);
        }
        // The copy of the record is made before the lock.
        let record = entry.encode();
        let mut p = self.pending.lock();
        p.last += 1;
        if !self.failed.load(Ordering::Acquire) {
            p.bytes += framed(record.payload()) + 1;
            p.records.push(record);
        }
        Lsn(p.last)
    }

    /// The bytes that are held in RAM.
    pub(crate) fn held_bytes(&self) -> usize {
        self.pending.lock().bytes
    }

    pub(crate) fn is_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    /// Writes the queued records into the journal, with `writer` held. An
    /// error sets `failed`; the records of this write-out are lost.
    fn drain_held(&self, w: &mut Written) -> Result<(), WalError> {
        let (batch, last) = {
            let mut p = self.pending.lock();
            p.bytes = 0;
            (std::mem::take(&mut p.records), p.last)
        };
        if self.failed.load(Ordering::Acquire) {
            w.done = last;
            return Err(write_failed());
        }
        assert_none_at_least(Rank::Store);
        for record in &batch {
            match self.log.append_record(record) {
                Ok(at) => w.last = Some(at),
                Err(e) => {
                    self.failed.store(true, Ordering::Release);
                    w.done = last;
                    return Err(e.into());
                }
            }
        }
        w.done = last;
        Ok(())
    }

    /// Writes every record that was queued before this call (no sync).
    pub(crate) fn drain(&self) -> Result<(), WalError> {
        let mut w = self.writer.lock();
        self.drain_held(&mut w)
    }

    /// Makes the records up to `upto` reach the journal. Idempotent.
    pub(crate) fn write_out(&self, upto: Lsn) -> Result<(), WalError> {
        if upto.0 == 0 {
            return Ok(());
        }
        let mut w = self.writer.lock();
        // Under `writer`, `done` is final: a record up to it is in the
        // journal (or lost, if `failed`).
        if w.done >= upto.0 {
            return if self.is_failed() { Err(write_failed()) } else { Ok(()) };
        }
        self.drain_held(&mut w)
    }

    /// Writes the held records, then syncs the journal. No lock of the log is
    /// held across the sync (the journal has its own lock).
    pub(crate) fn sync(&self) -> Result<(), WalError> {
        self.drain()?;
        if self.is_failed() {
            return Err(write_failed());
        }
        assert_none_at_least(Rank::Store);
        if let Err(e) = self.log.sync() {
            self.failed.store(true, Ordering::Release);
            return Err(e.into());
        }
        Ok(())
    }

    /// See [`super::WalStrategy::replayed`].
    pub(crate) fn replayed(&self, upto: JournalLsn) {
        let mut w = self.writer.lock();
        if w.last.is_none_or(|l| l < upto) {
            w.last = Some(upto);
        }
    }

    /// See [`super::WalStrategy::cut`]. Under `writer`, so no write is in
    /// flight and the position of the last record is the cut.
    pub(crate) fn cut(&self) -> Result<WalCut, WalError> {
        let mut w = self.writer.lock();
        // A failure is cut too: the commit is the way back. The records of a
        // failed log are dropped as lost, not waited for.
        let _ = self.drain_held(&mut w);
        let old_failed = self.failed.swap(false, Ordering::AcqRel);
        Ok(WalCut { last: w.last, old_failed })
    }

    /// See [`super::WalStrategy::commit_head`].
    pub(crate) fn commit_head(
        &self,
        cut: &WalCut,
        cs: &chunk_store::ChunkStore,
        head: chunk_store::ObjectId,
        note: &[u8],
    ) -> Result<(), WalError> {
        // The records after the cut are durable before the commit stops the
        // replay of the records before it.
        // Every pre-cut mutation is now represented by the durable
        // objects. If nothing follows the cut, publishing their head is
        // the durability fence. Relogged extents and any other suffix
        // still take the full WAL path before changing the head.
        let started = std::time::Instant::now();
        self.drain()?;
        let drain_ms = started.elapsed().as_millis();
        let journal_sync_ms = if cut.old_failed || self.is_failed() || !self.log.checkpoint_covers(cut.last) {
            let t = std::time::Instant::now();
            self.sync()?;
            t.elapsed().as_millis().to_string()
        } else {
            "skipped".to_string()
        };
        assert_none_at_least(Rank::Store);
        let t = std::time::Instant::now();
        cs.commit_branch(&self.log, head, crate::kinds::K_COMMIT, note, cut.last)
            .map(drop)
            .map_err(head_write_err)?;
        // The head split of a commit for the S7 record (EVID-02); prints only
        // when `LOG_SYNCS` is on (the mount daemon and S7).
        if chunk_store::LOG_SYNCS.load(Ordering::Relaxed) {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            eprintln!(
                "[t={}.{:03}][commit-head] drain_ms={drain_ms} journal_sync_ms={journal_sync_ms} commit_branch_ms={}",
                now.as_secs(),
                now.subsec_millis(),
                t.elapsed().as_millis()
            );
        }
        Ok(())
    }
}
