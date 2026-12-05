/// Tests for the WalStrategy implementations on the journal of a branch.
use std::sync::Arc;

use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, replay, FlushOnFsyncWal, NoWal, PerOpWal, PeriodicWal, Record, WalConfig, WalEntry, WalStrategy};
use storage_engine::BranchLog;
use tempfile::TempDir;

/// The records of the journal as (kind, bytes): `op`.
fn records(log: &BranchLog) -> Vec<(&'static str, Vec<u8>)> {
    let mut out = Vec::new();
    replay(log, &mut |r| {
        let Record::Op(b) = r;
        out.push(("op", b.to_vec()));
        Ok(())
    })
    .unwrap();
    out
}

/// The journal of a new branch in `dir`.
fn journal(dir: &TempDir) -> Arc<BranchLog> {
    StoreIo::open_on_branch(dir.path()).unwrap().1
}

fn op(n: u8) -> WalEntry {
    WalEntry::Op { bytes: vec![n; 10] }
}

// ─── NoWal ──────────────────────────────────────────────────────────────────

/// NoWal::log_mutation returns Ok.
#[test]
fn test_no_wal_log_mutation() {
    let wal = NoWal;
    assert!(wal.log_mutation(&op(1)).is_ok());
}

/// NoWal::flush_and_sync returns Ok.
#[test]
fn test_no_wal_flush_and_sync() {
    let wal = NoWal;
    assert!(wal.flush_and_sync().is_ok());
}

/// NoWal::shutdown returns Ok.
#[test]
fn test_no_wal_shutdown() {
    let wal = NoWal;
    assert!(wal.shutdown().is_ok());
}

// ─── PerOpWal ────────────────────────────────────────────────────────────────

/// PerOpWal::log_mutation writes the record into the journal at once.
#[test]
fn test_per_op_wal_log_mutation_writes_the_record() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = PerOpWal::new(Arc::clone(&log));
    wal.log_mutation(&op(1)).unwrap();
    assert_eq!(records(&log), [("op", vec![1; 10])]);
    wal.shutdown().unwrap();
}

/// PerOpWal::flush_and_sync keeps the records that were written before it.
#[test]
fn test_per_op_wal_flush_and_sync() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = PerOpWal::new(Arc::clone(&log));
    wal.log_mutation(&op(2)).unwrap();
    wal.flush_and_sync().unwrap();
    wal.shutdown().unwrap();
    assert_eq!(records(&log).len(), 1);
}

// ─── FlushOnFsyncWal ─────────────────────────────────────────────────────────

/// FlushOnFsyncWal::log_mutation alone does NOT write to the journal.
#[test]
fn test_flush_on_fsync_wal_buffers_entries() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = FlushOnFsyncWal::new(Arc::clone(&log));
    wal.log_mutation(&op(3)).unwrap();
    // No flush_and_sync: the record is in RAM only.
    assert_eq!(records(&log).len(), 0, "buffered entries must not be in the journal before flush");
}

/// FlushOnFsyncWal::flush_and_sync writes all buffered entries.
#[test]
fn test_flush_on_fsync_wal_flush_writes_entries() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = FlushOnFsyncWal::new(Arc::clone(&log));
    wal.log_mutation(&op(4)).unwrap();
    wal.log_mutation(&op(5)).unwrap();
    wal.flush_and_sync().unwrap();
    wal.shutdown().unwrap();
    assert_eq!(records(&log), [("op", vec![4; 10]), ("op", vec![5; 10])]);
}

// ─── PeriodicWal ─────────────────────────────────────────────────────────────

/// PeriodicWal::shutdown writes all pending entries.
#[test]
fn test_periodic_wal_shutdown_flushes_entries() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = PeriodicWal::new(Arc::clone(&log));
    wal.log_mutation(&op(6)).unwrap();
    wal.log_mutation(&op(7)).unwrap();
    wal.shutdown().unwrap();
    assert_eq!(records(&log).len(), 2);
}

// --- log_durable and the no-wal strategy through create_wal ------------------

fn four_configs() -> [(&'static str, WalConfig); 4] {
    [
        ("per-op", WalConfig::PerOp),
        ("flush-on-fsync", WalConfig::FlushOnFsync),
        ("periodic", WalConfig::Periodic { interval_secs: 0 }),
        ("no-wal", WalConfig::NoWal),
    ]
}

/// Under every strategy, a record is in the journal as soon as `log_durable`
/// returns: no flush, no shutdown.
#[test]
fn log_durable_reaches_the_file_under_every_config() {
    for (name, config) in four_configs() {
        let dir = TempDir::new().unwrap();
        let log = journal(&dir);
        let wal = create_wal(config, Arc::clone(&log)).unwrap();
        wal.log_durable(&op(1)).unwrap();
        wal.log_durable(&op(2)).unwrap();
        let got = records(&log);
        // The no-wal strategy drops requests.
        assert_eq!(got.len(), if name == "no-wal" { 0 } else { 2 }, "{name}");
    }
}

/// The no-wal strategy drops Op records; a cut with no record gives a
/// position that covers nothing.
#[test]
fn no_wal_drops_ops() {
    let dir = TempDir::new().unwrap();
    let log = journal(&dir);
    let wal = create_wal(WalConfig::NoWal, Arc::clone(&log)).unwrap();
    wal.log_mutation(&op(1)).unwrap();
    wal.flush_and_sync().unwrap();
    assert!(records(&log).is_empty(), "no Op record is queued");
    let cut = wal.cut().unwrap().expect("a journal has cuts");
    assert!(cut.last.is_none(), "the cut covers no record");
}
