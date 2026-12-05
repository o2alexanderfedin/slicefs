//! Periodic WAL strategy — holds records in RAM as `FlushOnFsyncWal` does
//! (fsync, fsyncdir and commit write and sync them; past `BUFFER_CAP_BYTES`
//! they go to the journal with no sync), and a timer thread also writes and
//! syncs them every `interval`.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;

use chunk_store::sync::{Mutex, Rank};
use std::thread::JoinHandle;
use std::time::Duration;

use storage_engine::BranchLog;

use super::buffered::BufferedLog;
use super::{WalCut, WalEntry, WalError, WalStrategy};

/// The timer thread. Dropping `stop` ends it.
struct Timer {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<()>,
}

/// WAL that holds mutations in RAM and syncs them on a timer, on an explicit
/// `flush_and_sync`, and at shutdown.
pub struct PeriodicWal {
    log: Arc<BufferedLog>,
    timer: Mutex<Option<Timer>>,
}

impl PeriodicWal {
    /// A `PeriodicWal` on the journal `log` of the branch, with no timer:
    /// only `flush_and_sync`, the cap and shutdown write records.
    pub fn new(log: Arc<BranchLog>) -> Self {
        PeriodicWal {
            log: Arc::new(BufferedLog::new(log)),
            timer: Mutex::new(Rank::Store, None),
        }
    }

    /// Like `new`, with a thread that calls `flush_and_sync` each `interval`.
    /// A zero `interval` starts no thread. Drop and `shutdown` stop the thread.
    pub fn with_interval(log: Arc<BranchLog>, interval: Duration) -> std::io::Result<Self> {
        let wal = Self::new(log);
        if !interval.is_zero() {
            // The thread holds only the log, never the PeriodicWal, so the
            // drop of the PeriodicWal can stop and join it.
            let log = Arc::clone(&wal.log);
            let (stop, wake) = mpsc::channel::<()>();
            let thread = std::thread::Builder::new()
                .name("slicefs-wal-sync".into())
                .spawn(move || {
                    while let Err(RecvTimeoutError::Timeout) = wake.recv_timeout(interval) {
                        if let Err(e) = log.flush_and_sync() {
                            tracing::warn!("periodic write-log sync failed: {e}");
                        }
                    }
                })?;
            *wal.timer.lock() = Some(Timer { stop, thread });
        }
        Ok(wal)
    }

    /// Stop the timer thread and wait for it to end. Does nothing if no
    /// thread runs.
    fn stop_timer(&self) {
        let timer = self.timer.lock().take();
        if let Some(Timer { stop, thread }) = timer {
            drop(stop);
            let _ = thread.join();
        }
    }
}

impl Drop for PeriodicWal {
    fn drop(&mut self) {
        self.stop_timer();
    }
}

impl WalStrategy for PeriodicWal {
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
        self.stop_timer();
        self.flush_and_sync()
    }

    fn replayed(&self, upto: super::JournalLsn) {
        self.log.replayed(upto)
    }

    fn branch_log(&self) -> Option<&Arc<BranchLog>> {
        Some(self.log.branch_log())
    }
}
