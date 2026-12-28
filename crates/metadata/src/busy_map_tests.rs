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
