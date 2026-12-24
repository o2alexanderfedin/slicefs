//! Write log records (#20) on the journal of a branch: the requests after the
//! last commit are returned in order; a commit is the cut.

use metadata::wal::WalConfig;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

#[path = "support/branch.rs"]
pub mod branch;
use branch::{reload, store_on, view};

#[test]
fn records_after_the_last_commit_come_back_in_order() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync] {
        let dir = TempDir::new().unwrap();
        let meta = store_on(dir.path(), config);
        meta.log_op(b"before".to_vec());
        let root = meta.commit().unwrap();
        meta.log_op(b"one".to_vec());
        meta.log_op(b"two".to_vec());
        meta.flush_wal().unwrap();
        // A crash now: the records were synced by flush_wal (fsync).
        let v = view(&meta);
        assert_eq!(v.head.map(|h| h.root), Some(root));
        assert_eq!(v.ops, vec![b"one".to_vec(), b"two".to_vec()]);
    }
}

#[test]
fn a_commit_cuts_the_log() {
    let dir = TempDir::new().unwrap();
    let meta = store_on(dir.path(), WalConfig::PerOp);
    meta.log_op(b"x".to_vec());
    meta.commit().unwrap();
    assert!(view(&meta).ops.is_empty());
}

#[test]
fn each_commit_keeps_only_the_log_after_it() {
    for config in [WalConfig::PerOp, WalConfig::FlushOnFsync] {
        let dir = TempDir::new().unwrap();
        let meta = store_on(dir.path(), config);
        meta.log_op(vec![1; 1000]);
        meta.commit().unwrap();
        let first_head = meta.head_commit();
        for _ in 0..3 {
            meta.log_op(vec![2; 1000]);
            meta.commit().unwrap();
        }
        let root = meta.commit().unwrap();
        // CMT-02: the commits of an unchanged tree keep the head commit.
        let head = meta.head_commit();
        assert!(head.is_some());
        assert_eq!(head, first_head, "three unchanged commits kept the head commit of the first");
        meta.log_op(b"after".to_vec());
        meta.flush_wal().unwrap();
        assert_eq!(meta.head_commit(), head);
        let v = view(&meta);
        assert_eq!(v.head.as_ref().map(|h| h.commit), head);
        assert_eq!(v.head.map(|h| h.root), Some(root));
        assert_eq!(v.ops, vec![b"after".to_vec()]);
    }
}

#[test]
fn a_commit_makes_its_objects_durable_before_the_root() {
    use slicefs_traits::metadata::InodeMeta;
    let dir = TempDir::new().unwrap();
    let meta = store_on(dir.path(), WalConfig::PerOp);
    let io = meta.io().clone();
    meta.commit().unwrap();
    let before = io.lock().unwrap().sync_count();
    let f = InodeMeta::new_file(0, 0, 0, 0o100_644);
    let ino = meta.create_inode(&f).unwrap();
    meta.link(1, "f", ino).unwrap();
    meta.commit().unwrap();
    let io = io.lock().unwrap();
    assert_eq!(io.unsynced_count(), 0, "every object written by the commit is synced");
    assert!(io.sync_count() > before, "the commit synced its objects");
}

#[test]
fn the_log_continues_in_a_later_open() {
    let dir = TempDir::new().unwrap();
    let root = {
        let meta = store_on(dir.path(), WalConfig::PerOp);
        meta.log_op(b"old".to_vec());
        let root = meta.commit().unwrap();
        meta.log_op(b"one".to_vec());
        meta.flush_wal().unwrap();
        root
    };
    // A later daemon logs into the same journal (and crashes before a commit).
    let next = reload(dir.path());
    next.log_op(b"two".to_vec());
    next.flush_wal().unwrap();
    let v = view(&next);
    assert_eq!(v.head.map(|h| h.root), Some(root));
    assert_eq!(v.ops, vec![b"one".to_vec(), b"two".to_vec()]);
}

// #106: the mount streams the journal. A replay reads the records that were
// there when it began: a record that its own callback logs is not read in the
// same pass, and memory does not grow with the log.
#[test]
fn records_added_during_a_replay_are_not_read() {
    use metadata::wal::{replay, Record, WalEntry, WalStrategy};
    let dir = TempDir::new().unwrap();
    let meta = store_on(dir.path(), WalConfig::PerOp);
    meta.commit().unwrap();
    meta.log_op(b"one".to_vec());
    meta.log_op(b"two".to_vec());
    meta.flush_wal().unwrap();
    let log = meta.branch_log().unwrap();
    let wal = metadata::wal::PerOpWal::new(std::sync::Arc::clone(&log));
    let mut seen = Vec::new();
    replay(&log, &mut |r| {
        let Record::Op(b) = r;
        {
            seen.push(b.to_vec());
            wal.log_mutation(&WalEntry::Op { bytes: b"late".to_vec() }).unwrap();
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, vec![b"one".to_vec(), b"two".to_vec()]);
}
