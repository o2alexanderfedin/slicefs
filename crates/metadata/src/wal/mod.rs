//! Pluggable write log (WAL) strategies, on the journal of a branch.
//!
//! The `WalStrategy` trait is the abstraction through which all Dictionary
//! mutations flow. Four implementations cover the full durability/throughput
//! trade-off spectrum:
//!
//! | Strategy     | Survives a crash of the daemon         | Survives a power loss      |
//! |--------------|----------------------------------------|----------------------------|
//! | PerOp        | Each completed request                 | After fsync or commit      |
//! | FlushOnFsync | All but at most the last 4 MiB of records | After fsync or commit   |
//! | Periodic     | As FlushOnFsync                        | After fsync, commit, timer |
//! | NoWal        | Only the last commit                   | Only the last commit       |
//!
//! The file layer of a strategy is the journal of the branch that the mount
//! writes: [`storage_engine::BranchLog`] (`append`, `sync`, `commit`,
//! `replay`). A journal record is one byte of type, then the payload. The
//! only type is `Op` (0x10): a file system request.
//!
//! PerOp writes each operation record into the journal at once (no disk
//! sync). FlushOnFsync and Periodic hold records in RAM, at most
//! `BUFFER_CAP_BYTES`; past it they write them with no sync. After a crash
//! with no fsync, these two modes can bring back a file as a correct first
//! part of its data (#98).
//!
//! `WalConfig::NoWal` is `PerOpWal::without_ops`: it drops the request (`Op`)
//! records, so the journal gets no records. A commit still writes the head of
//! the branch. The `NoWal` unit struct writes nothing; it is for in-memory
//! tests.
//!
//! `WalStrategy::log_durable` writes a record and syncs the journal before
//! the call returns (`--wal no-wal` drops an `Op` record).
//!
//! # Locks (LOCK-04, INT-06)
//!
//! A request logs in two steps: `append` under the locks of its apply (a
//! memory copy and an LSN, no I/O), then `write_out` after it released them.
//! No `BranchLog` call runs while a `Rank::Store` lock is held: the debug
//! check `assert_none_at_least(Rank::Store)` runs before each one.

mod buffered;
pub mod flush_on_fsync;
mod journal;
pub mod no_wal;
pub mod per_op;
pub mod periodic;

pub use flush_on_fsync::FlushOnFsyncWal;
#[cfg(test)]
pub(crate) use journal::head_write_err;
pub use no_wal::NoWal;
pub use per_op::PerOpWal;
pub use periodic::PeriodicWal;

use std::sync::Arc;
use thiserror::Error;

/// The position of a record in the journal of a branch.
pub use storage::Lsn as JournalLsn;

use chunk_store::ChunkStore;
use storage_engine::BranchLog;

/// Flush-on-fsync and periodic write their held records to the journal (no
/// fsync) when the records pass this size, so the RAM of the write log stays
/// at most this size (#98).
pub const BUFFER_CAP_BYTES: usize = 4 * 1024 * 1024;

/// The type byte of an `Op` record of the journal.
const REC_OP: u8 = 0x10;

/// A logical WAL entry representing a metadata state change.
#[derive(Debug, Clone)]
pub enum WalEntry {
    /// A file system request since the last commit (#20 write log). The bytes
    /// are encoded by the file system; the store only keeps them in order.
    /// Not synced on its own: `flush_and_sync` (fsync, commit) makes it
    /// survive a power loss. PerOp writes it into the journal at once.
    Op { bytes: Vec<u8> },
}

impl WalEntry {
    /// The bytes of the journal record: the type, then the payload.
    pub(crate) fn encode(&self) -> storage_engine::BranchRecord {
        match self {
            WalEntry::Op { bytes } => storage_engine::BranchRecord::new(&[REC_OP], bytes),
        }
    }
}

/// One record of the journal, as a replay gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record<'a> {
    /// A file system request.
    Op(&'a [u8]),
}

/// Reads a record of the journal. A record that a replay cannot read refuses
/// the replay: a record that it skipped would lose a request.
pub fn decode_record(rec: &[u8]) -> Result<Record<'_>, WalError> {
    let bad = |what: String| WalError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what));
    match rec.split_first() {
        Some((&REC_OP, payload)) => Ok(Record::Op(payload)),
        Some((t, _)) => Err(bad(format!("a journal record of the type 0x{t:02x}"))),
        None => Err(bad("an empty journal record".into())),
    }
}

/// Streams the records of the journal that no commit covers, in order. It
/// holds one record at a time. `f` may call the log (the replay of a request
/// logs it again); the replay reads the records that were there when it began.
/// Gives the journal position of the last record that it read (`None`: no
/// record), which a caller that applied them all passes to
/// [`WalStrategy::replayed`].
pub fn replay(
    log: &BranchLog,
    f: &mut dyn FnMut(Record<'_>) -> Result<(), WalError>,
) -> Result<Option<JournalLsn>, WalError> {
    let mut failed = None;
    let mut last = None;
    let r = log.replay(&mut |at, rec| {
        last = Some(at);
        match decode_record(rec).and_then(&mut *f) {
            Ok(()) => Ok(()),
            Err(e) => {
                failed = Some(e);
                Err(storage_engine::Error::Corrupt("the replay stopped".into()))
            }
        }
    });
    match (failed, r) {
        (Some(e), _) => Err(e),
        (None, r) => r.map(|()| last).map_err(WalError::from),
    }
}

/// Errors returned by WAL operations.
#[derive(Debug, Error)]
pub enum WalError {
    #[error("write log I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<storage_engine::Error> for WalError {
    fn from(e: storage_engine::Error) -> Self {
        WalError::Io(match e {
            storage_engine::Error::Io(e) => e,
            e => std::io::Error::other(e.to_string()),
        })
    }
}

/// Selects which WAL strategy to use.
#[derive(Debug, Clone)]
pub enum WalConfig {
    /// Write each operation record into the journal at once with no sync.
    PerOp,
    /// Hold up to `BUFFER_CAP_BYTES` of records in RAM; write and sync them
    /// on an explicit `flush_and_sync`.
    FlushOnFsync,
    /// As `FlushOnFsync`, and a timer also syncs every `interval_secs`
    /// (0: no timer).
    Periodic { interval_secs: u64 },
    /// No request log: request (`Op`) records are dropped, so requests since
    /// the last commit are lost on a crash (`PerOpWal::without_ops`).
    NoWal,
}

/// Log sequence number: the place of a record in the write log. Given out
/// by [`WalStrategy::append`] in the order the records are written. It is not
/// the position in the journal (`storage::Lsn`): a buffered strategy has no
/// journal position until it writes the record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Lsn(pub u64);

/// Abstraction over durability strategies for Dictionary mutations.
///
/// All implementations must be `Send + Sync` to allow use behind `Arc`.
///
/// A request logs in two steps (LOCK-04): `append` under the locks of its
/// apply (a memory copy and an LSN, no I/O), then `write_out` after it
/// released them and before it replies.
pub trait WalStrategy: Send + Sync {
    /// Put the record in the in-memory queue of the log and return its LSN.
    /// Memory only: takes one short lock and never waits for the journal or
    /// the disk.
    fn append(&self, entry: &WalEntry) -> Result<Lsn, WalError>;
    /// Make the records up to `upto` reach the place the strategy promises
    /// for a completed request (PerOp: written into the journal, in LSN
    /// order; buffered: held in RAM up to the cap). Idempotent: an LSN already
    /// written out returns at once. An error means a record up to `upto` may
    /// be lost.
    fn write_out(&self, upto: Lsn) -> Result<(), WalError>;
    /// Record a single mutation: `append`, then `write_out`.
    fn log_mutation(&self, entry: &WalEntry) -> Result<(), WalError> {
        let lsn = self.append(entry)?;
        self.write_out(lsn)
    }
    /// Record a change and return only after it is synced to disk: `append`,
    /// `write_out` of that record, then `flush_and_sync`. The first error is
    /// returned. It costs a disk sync per call.
    fn log_durable(&self, entry: &WalEntry) -> Result<(), WalError> {
        let lsn = self.append(entry)?;
        self.write_out(lsn)?;
        self.flush_and_sync()
    }
    /// Flush all buffered mutations to the journal and sync it.
    fn flush_and_sync(&self) -> Result<(), WalError>;
    /// Flush remaining mutations and release all resources.
    fn shutdown(&self) -> Result<(), WalError>;
    /// Start a new generation of the log (#108), for a commit whose head is
    /// written later: write the records so far into the journal (no disk
    /// sync) and say where the cut is. A request after this is in the next
    /// generation. Fast: no disk sync. `None`: no log.
    fn cut(&self) -> Result<Option<WalCut>, WalError> {
        Ok(None)
    }
    /// After `cut`, when every object that the head refers to is durable:
    /// sync the journal (the records after the cut hold the relog of the open
    /// files, and they must be durable before the commit stops the replay of
    /// the records before it), then commit `head` (an object of the kind
    /// `K_COMMIT`) to the branch with `ChunkStore::commit_branch`, covering the
    /// records up to the cut. Holds no lock of the log across a disk sync, so
    /// requests can log meanwhile. A strategy with no journal does nothing.
    fn commit_head(&self, _cut: &WalCut, _cs: &ChunkStore, _head: chunk_store::ObjectId, _note: &[u8]) -> Result<(), WalError> {
        Ok(())
    }
    /// Says that the caller applied every record of the journal up to `upto`
    /// (the requests in the recovery): the next
    /// commit covers them. A caller that did not apply them must not call it,
    /// or the commit would drop them. A strategy with no journal does nothing.
    fn replayed(&self, _upto: JournalLsn) {}
    /// The journal of the branch, for a replay. `None`: no journal.
    fn branch_log(&self) -> Option<&Arc<BranchLog>> {
        None
    }
    /// True when the log keeps the request records (`Op`), so that the next
    /// mount can replay the requests since the last commit. False for a log
    /// that drops them (`--wal-strategy no-wal`) or keeps nothing.
    fn records_ops(&self) -> bool {
        true
    }
}

/// Wait for the record write of `wait` to end, at most until `deadline`. At
/// the limit: an I/O error of kind `TimedOut` that [`is_write_wait`] tells.
/// A strategy that waits for another thread's record write uses it; the
/// strategies of the branch journal wait for no such write, so only the tests
/// of the store make this error.
#[cfg(test)]
pub(crate) fn wait_for(wait: &chunk_store::sync::SyncWait, deadline: std::time::Instant) -> Result<(), WalError> {
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    if wait.wait_timeout(left) {
        return Ok(());
    }
    Err(WalError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, WriteWaitTimeout)))
}

/// The inner error of a `wait_for` that reached its limit.
#[derive(Debug)]
struct WriteWaitTimeout;

impl std::fmt::Display for WriteWaitTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a write-log record write did not end in time")
    }
}

impl std::error::Error for WriteWaitTimeout {}

/// True if `e` is the error of a `wait_for` that reached its limit. Only the
/// tests of the store make it: `wait_for` is `#[cfg(test)]`, and no strategy of
/// the branch journal has such a wait. Nothing is lost then, and the log is
/// not failed: the records stay queued (or held), and the next write-out,
/// fsync or cut writes them.
pub fn is_write_wait(e: &WalError) -> bool {
    matches!(e, WalError::Io(e) if e.get_ref().is_some_and(|r| r.is::<WriteWaitTimeout>()))
}

/// A generation switch of the write log (see [`WalStrategy::cut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalCut {
    /// The journal position of the last record that was written before the
    /// cut (`storage::Lsn`). The commit covers the records up to it. `None`:
    /// this log wrote no record yet.
    pub last: Option<storage::Lsn>,
    /// A write of the journal before the cut failed: records before the cut
    /// may be lost, and fsync must fail until this commit's head.
    pub old_failed: bool,
}

/// Factory: create a boxed `WalStrategy` from a `WalConfig`, over the journal
/// of the branch that this mount writes.
pub fn create_wal(config: WalConfig, log: Arc<BranchLog>) -> Result<Box<dyn WalStrategy>, WalError> {
    match config {
        WalConfig::PerOp => Ok(Box::new(PerOpWal::new(log))),
        WalConfig::FlushOnFsync => Ok(Box::new(FlushOnFsyncWal::new(log))),
        WalConfig::Periodic { interval_secs } => {
            let interval = std::time::Duration::from_secs(interval_secs);
            Ok(Box::new(PeriodicWal::with_interval(log, interval)?))
        }
        WalConfig::NoWal => Ok(Box::new(PerOpWal::without_ops(log))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strategy whose append or sync fails, to see that `log_durable`
    /// returns the error (T-31-12).
    struct Failing {
        fail_append: bool,
    }

    impl WalStrategy for Failing {
        fn append(&self, _: &WalEntry) -> Result<Lsn, WalError> {
            if self.fail_append {
                return Err(WalError::Io(std::io::Error::other("append failed")));
            }
            Ok(Lsn(1))
        }
        fn write_out(&self, _: Lsn) -> Result<(), WalError> {
            Ok(())
        }
        fn flush_and_sync(&self) -> Result<(), WalError> {
            Err(WalError::Io(std::io::Error::other("sync failed")))
        }
        fn shutdown(&self) -> Result<(), WalError> {
            Ok(())
        }
    }

    #[test]
    fn log_durable_returns_the_error_of_a_failing_append_or_sync() {
        let e = Failing { fail_append: true }.log_durable(&WalEntry::Op { bytes: vec![1] }).unwrap_err();
        assert!(e.to_string().contains("append failed"), "{e}");
        let e = Failing { fail_append: false }.log_durable(&WalEntry::Op { bytes: vec![1] }).unwrap_err();
        assert!(e.to_string().contains("sync failed"), "{e}");
    }

    // Issue #170: the timeout of a wait for another record write is told
    // from any other error.
    #[test]
    fn a_write_wait_timeout_is_told_from_a_failure() {
        let pending = chunk_store::sync::SyncWait::default();
        let e = wait_for(&pending, std::time::Instant::now()).unwrap_err();
        assert!(is_write_wait(&e), "{e}");
        assert_eq!(e.to_string(), "write log I/O error: a write-log record write did not end in time");
        let done = chunk_store::sync::SyncWait::default();
        done.done();
        assert!(wait_for(&done, std::time::Instant::now()).is_ok());
        assert!(!is_write_wait(&WalError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "a disk"))));
        assert!(!is_write_wait(&WalError::Io(std::io::Error::other("x"))));
    }

    #[test]
    fn a_record_round_trips_and_a_bad_one_is_refused() {
        let bytes = WalEntry::Op { bytes: vec![1, 2, 3] }.encode();
        assert_eq!(decode_record(bytes.payload()).unwrap(), Record::Op(&[1, 2, 3]));
        assert!(decode_record(&[]).is_err());
        assert!(decode_record(&[0x77, 1]).is_err(), "an unknown type is refused, not skipped");
        // The record types 0x05 and 0x06 were RefPut and RefDel: they are
        // refused now, and not skipped.
        assert!(decode_record(&[0x05, 1]).is_err());
        assert!(decode_record(&[0x06, 1]).is_err());
    }
}
