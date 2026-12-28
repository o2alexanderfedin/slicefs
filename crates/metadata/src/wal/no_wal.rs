//! No-op WAL strategy, for unit tests and in-memory use only. `--wal no-wal`
//! does not use it: that is `PerOpWal::without_ops`, which drops the request
//! records but still writes the head of the branch at a commit.

use super::{Lsn, WalEntry, WalError, WalStrategy};

/// A `WalStrategy` that does nothing. All operations return `Ok(())`.
///
/// Suitable for unit tests or scenarios where crash safety is not required.
pub struct NoWal;

impl WalStrategy for NoWal {
    fn append(&self, _entry: &WalEntry) -> Result<Lsn, WalError> {
        Ok(Lsn(0))
    }

    fn write_out(&self, _upto: Lsn) -> Result<(), WalError> {
        Ok(())
    }

    fn flush_and_sync(&self) -> Result<(), WalError> {
        Ok(())
    }

    fn shutdown(&self) -> Result<(), WalError> {
        Ok(())
    }

    fn records_ops(&self) -> bool {
        false
    }
}
