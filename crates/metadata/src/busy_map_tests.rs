//! The mapping of store errors to `MetaError` (owner answer Q1 of Phase 71):
//! `store_io::busy_or` and the sites that use it.

use crate::store_io::{busy_or, node_err};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetaError;
use std::error::Error as _;
use std::io;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);

fn corrupted(e: impl std::fmt::Display) -> MetaError {
    MetaError::Corrupted(format!("commit: object sync failed: {e}"))
}

/// `busy_or` keeps the old mapping of each error that is not busy, with
/// the same value, and makes `MetaError::Busy` of a busy one: with the
/// stall limit of a stall exit, with none for a hand-back exit, also
/// inside an `io::Error::other`. The source of `Busy` stays busy.
#[test]
fn busy_or_keeps_other_errors() {
    let disk = chunk_store::Error::Io(io::Error::other("disk gone"));
    match busy_or(disk, corrupted) {
        MetaError::Corrupted(t) => assert_eq!(t, "commit: object sync failed: chunk store I/O: disk gone"),
        e => panic!("a disk error gave {e:?}"),
    }
    let timed_out = chunk_store::Error::Io(io::Error::new(io::ErrorKind::TimedOut, "a WAL wait"));
    assert!(matches!(busy_or(timed_out, corrupted), MetaError::Corrupted(_)), "another TimedOut is not busy");
    let damaged = chunk_store::Error::Corrupt("bad".into());
    assert!(matches!(busy_or(damaged, |e| MetaError::Io(io::Error::other(e))), MetaError::Io(_)));
    let wrapped = io::Error::other(chunk_store::Error::Corrupt("bad".into()));
    assert!(matches!(busy_or(wrapped, corrupted), MetaError::Corrupted(_)));
    // node_err keeps `Io` for an I/O error that is not busy.
    let e = node_err("node", &ObjectKey::ZERO, chunk_store::Error::Io(io::Error::other("disk gone")));
    assert!(matches!(e, MetaError::Io(_)), "{e:?}");

    for (busy, want) in [
        (chunk_store::test_busy_error(LIMIT, true), Some(LIMIT)),
        (chunk_store::test_busy_error(LIMIT, false), None),
    ] {
        let text = busy.to_string();
        let check = |got: MetaError| {
            let MetaError::Busy { stall, .. } = &got else { panic!("{text} gave {got:?}") };
            assert_eq!(*stall, want, "{text}");
            let source = got.source().expect("the source of Busy");
            assert!(chunk_store::is_store_busy(source), "the source is not busy: {source:?}");
            assert_eq!(chunk_store::store_busy_limit(source), want);
        };
        check(busy_or(io::Error::other(chunk_store::test_busy_error(LIMIT, want.is_some())), corrupted));
        check(busy_or(busy, |_| panic!("a busy error took the old mapping")));
    }
}

/// `node_err` maps a busy store error to `MetaError::Busy` (before the old
/// match takes the inner `io::Error` out of `chunk_store::Error::Io`, which
/// `is_store_busy` does not know). Another I/O error stays `Io`.
#[test]
fn node_err_of_a_busy_store_error_is_busy() {
    let e = node_err("node", &ObjectKey::ZERO, chunk_store::test_busy_error(LIMIT, true));
    let MetaError::Busy { stall, .. } = &e else { panic!("a busy node error gave {e:?}") };
    assert_eq!(*stall, Some(LIMIT));
    assert!(chunk_store::is_store_busy(e.source().expect("the source")));
    let e = node_err("node", &ObjectKey::ZERO, chunk_store::Error::Missing(chunk_store::ObjectId([7; chunk_store::ID_LEN])));
    assert!(matches!(e, MetaError::Corrupted(_)), "{e:?}");
}

/// `tree_err` maps the store error inside `prolly::Error::Store` to
/// `MetaError::Busy` when it is busy (a whole `prolly::Error` is never busy
/// for `is_store_busy`).
#[test]
fn tree_err_of_a_busy_store_error_is_busy() {
    let e = crate::pmap::tree_err("inode", prolly::Error::Store(chunk_store::test_busy_error(LIMIT, false)));
    assert!(matches!(e, MetaError::Busy { stall: None, .. }), "{e:?}");
    let e = crate::pmap::tree_err("inode", prolly::Error::Store(chunk_store::Error::Io(io::Error::other("disk gone"))));
    assert!(matches!(e, MetaError::Io(_)), "{e:?}");
}

/// Review CR-01 of Phase 71: a busy head write of a commit
/// (`ChunkStore::commit_branch`, whose flush waits for an upload slot) gives
/// `MetaError::Busy`, not `Corrupted("commit: head write failed: ..")`. The
/// error goes through the map of the journal (`head_write_err`) and the map
/// of the commit (`head_err`), as `finish_commit_outcome` does it. Another
/// head-write error keeps the old text.
#[test]
fn a_busy_head_write_of_a_commit_is_busy() {
    let e = crate::store::head_err(crate::wal::head_write_err(chunk_store::test_busy_error(LIMIT, true)));
    let MetaError::Busy { stall, .. } = &e else { panic!("a busy head write gave {e:?}") };
    assert_eq!(*stall, Some(LIMIT));
    assert!(chunk_store::is_store_busy(e.source().expect("the source of Busy")), "{e:?}");
    let e = crate::store::head_err(crate::wal::head_write_err(chunk_store::Error::Io(io::Error::other("disk gone"))));
    match e {
        MetaError::Corrupted(t) => assert_eq!(t, "commit: head write failed: write log I/O error: chunk store I/O: disk gone"),
        e => panic!("a disk error of the head write gave {e:?}"),
    }
}
