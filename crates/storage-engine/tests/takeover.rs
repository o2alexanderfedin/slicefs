//! The takeover of a branch by the machine that had it (issue #313).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use storage::SharedDir;
use storage_engine::{BranchLog, Store, Tuning};

fn dir_store(dir: &Path, t: Tuning) -> Store {
    let d = Arc::new(SharedDir::open(&dir.join("store")).unwrap());
    let mut s = Store::new(d.clone(), d, dir.join("scratch"));
    std::fs::create_dir_all(&s.scratch).unwrap();
    s.t = t;
    s
}

#[test]
fn same_host_remount_after_a_crash_is_fast() {
    let dir = tempfile::tempdir().unwrap();
    let t = Tuning {
        renew: Duration::from_secs(1),
        poll: Duration::from_millis(100),
        expire: Duration::from_secs(60),
        ..Tuning::default()
    };
    let s = dir_store(dir.path(), t);
    let local = dir.path().join("local");
    let (w, mut log) = BranchLog::open(&s, "b", &local).unwrap();
    let a = log.append(b"a").unwrap();
    let root = w.put(b"one").unwrap();
    let commit = log.commit(&w, root, 0, b"", Some(a)).unwrap();
    // A killed process: the lock goes, and the lease stays.
    drop((w, log));
    let start = Instant::now();
    let (w, _log) = BranchLog::open(&s, "b", &local).unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(w.head().unwrap().root, commit.root);
}
