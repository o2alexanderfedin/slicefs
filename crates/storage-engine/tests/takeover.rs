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
    let (w, log) = BranchLog::open(&s, "b", &local).unwrap();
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

mod virtual_time {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use storage::mem_shared::MemShared;
    use storage_engine::conformance::{MemHome, VirtualClock};
    use storage_engine::{
        BranchLog, Clock, Error, OpenOptions, Reader, Store, WaitInfo, Writer, object_id,
    };

    fn world() -> (Store, Arc<VirtualClock>) {
        let m = Arc::new(MemShared::new());
        let mut s = Store::new(m.clone(), m, std::env::temp_dir());
        let clock = Arc::new(VirtualClock::default());
        s.clock = clock.clone();
        (s, clock)
    }

    type Opened = (Writer, BranchLog);

    fn open(s: &Store, home: &MemHome, opts: &OpenOptions) -> Result<Opened, Error> {
        BranchLog::open_with(s, "b", home, opts)
    }

    /// A machine commits one record and is killed: the lease stays.
    fn crashed(s: &Store, home: &MemHome) -> storage_engine::Commit {
        let (w, log) = open(s, home, &OpenOptions::default()).unwrap();
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap()
    }

    fn watching() -> (OpenOptions, Arc<Mutex<Vec<WaitInfo>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let opts = OpenOptions {
            on_wait: Some(Arc::new(move |i| log.lock().unwrap().push(i))),
            ..OpenOptions::default()
        };
        (opts, seen)
    }

    #[test]
    fn the_same_host_waits_one_renew_and_not_expire() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let commit = crashed(&s, &home);
        let (opts, seen) = watching();
        let (w, _log) = open(&s, &home, &opts).unwrap();
        assert_eq!(w.head().unwrap().root, commit.root);
        let waited = clock.now();
        assert!(waited >= s.t.renew + s.t.poll, "{waited:?}");
        assert!(waited <= s.t.renew + 2 * s.t.poll, "{waited:?}");
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|i| i.most == s.t.renew + s.t.poll));
    }

    #[test]
    fn another_home_waits_for_expire() {
        let (s, clock) = world();
        let commit = crashed(&s, &MemHome::new(1));
        let (opts, _) = watching();
        let (w, _log) = open(&s, &MemHome::new(2), &opts).unwrap();
        assert_eq!(w.head().unwrap().root, commit.root);
        assert!(clock.now() >= s.t.expire, "{:?}", clock.now());
    }

    #[test]
    fn host_id_mismatch_falls_back_to_the_wait() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        // The journal has the writer, but the machine is another one.
        let copy = home.copy_as(2);
        let (_w, _log) = open(&s, &copy, &OpenOptions::default()).unwrap();
        assert!(clock.now() >= s.t.expire, "{:?}", clock.now());
    }

    #[test]
    fn a_copied_journal_of_a_live_writer_is_busy() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let (w, log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let w = Arc::new(w);
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
        // The home is copied to a second place, and the writer lives on.
        let copy = home.copy();
        // The writer has just renewed: this is the worst time for the watch.
        w.renew().unwrap();
        let last = Arc::new(AtomicU64::new(0));
        let renew = s.t.renew;
        let live = {
            let (w, last) = (w.clone(), last.clone());
            move |now: Duration| {
                if now.as_nanos() as u64 - last.load(Ordering::SeqCst) >= renew.as_nanos() as u64 {
                    w.renew().unwrap();
                    last.store(now.as_nanos() as u64, Ordering::SeqCst);
                }
            }
        };
        let e = clock.beside(live, || open(&s, &copy, &OpenOptions::default()));
        assert!(matches!(e, Err(Error::BranchBusy)), "{:?}", e.map(|_| ()));
        assert!(clock.now() <= s.t.renew + 2 * s.t.poll, "{:?}", clock.now());
        // The first writer goes on.
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
    }

    #[test]
    fn a_live_writer_is_busy_at_once_on_the_same_host() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let _live = open(&s, &home, &OpenOptions::default()).unwrap();
        let e = open(&s, &home, &OpenOptions::default());
        assert!(matches!(e, Err(Error::BranchBusy)));
        assert_eq!(clock.now(), Duration::ZERO);
    }

    #[test]
    fn force_takes_over_at_once_and_the_old_writer_loses_its_lease() {
        let (s, clock) = world();
        let (h1, h2) = (MemHome::new(1), MemHome::new(2));
        let (w, log) = open(&s, &h1, &OpenOptions::default()).unwrap();
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        let commit = log.commit(&w, root, 0, b"", Some(a)).unwrap();
        let more = w.put(b"not committed").unwrap();
        let opts = OpenOptions {
            force_takeover: true,
            ..OpenOptions::default()
        };
        let (w2, _log2) = open(&s, &h2, &opts).unwrap();
        assert_eq!(clock.now(), Duration::ZERO, "no wait");
        assert_eq!(s.t.expire, storage_engine::Tuning::default().expire);
        // The old writer cannot renew or commit any more.
        assert!(matches!(w.renew(), Err(Error::LeaseLost)));
        let a = log.append(b"b").unwrap();
        let e = log.commit(&w, more, 0, b"", Some(a));
        assert!(matches!(e, Err(Error::LeaseLost)), "{:?}", e.map(|_| ()));
        // Its last commit reads back whole.
        assert_eq!(w2.head().unwrap().root, commit.root);
        let r = Reader::open_branch(&s, "b", false).unwrap();
        assert_eq!(r.get(&object_id(b"data")).unwrap(), b"data");
    }

    #[test]
    fn force_names_the_writer_that_it_took_the_branch_from() {
        let (s, _) = world();
        // A branch with no lease: nothing to say.
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = told.clone();
        let opts = OpenOptions {
            force_takeover: true,
            on_force: Some(Arc::new(move |branch, who| log.lock().unwrap().push((branch.to_string(), who)))),
            ..OpenOptions::default()
        };
        let (w, l) = open(&s, &MemHome::new(1), &opts).unwrap();
        assert!(told.lock().unwrap().is_empty(), "the branch had no lease");
        // The lease of that writer stays (a kill); another machine forces.
        let held = w.id();
        drop((w, l));
        let (_w, _l) = open(&s, &MemHome::new(2), &opts).unwrap();
        assert_eq!(*told.lock().unwrap(), vec![("b".to_string(), held)]);
    }

    #[test]
    fn waiting_reports_progress() {
        let (s, _) = world();
        crashed(&s, &MemHome::new(1));
        let (opts, seen) = watching();
        let (_w, _log) = open(&s, &MemHome::new(2), &opts).unwrap();
        let seen = seen.lock().unwrap();
        let polls = (s.t.expire.as_nanos() / s.t.poll.as_nanos()) as usize;
        assert_eq!(seen.len(), polls);
        assert!(seen.iter().all(|i| i.most == s.t.expire && i.branch == "b"));
        assert!(seen.iter().all(|i| i.holder == seen[0].holder));
        assert!(seen.windows(2).all(|p| p[0].waited < p[1].waited));
        assert_eq!(seen.last().unwrap().waited, s.t.expire);
    }
}

#[test]
fn the_dir_home_has_one_host_id_that_stays() {
    use storage_engine::{DirHome, LogHome};
    let dir = tempfile::tempdir().unwrap();
    let a = DirHome::new(&dir.path().join("local")).host().unwrap();
    let b = DirHome::new(&dir.path().join("local")).host().unwrap();
    assert_eq!(a, b);
    let other = DirHome::new(&dir.path().join("other")).host().unwrap();
    assert_ne!(a, other);
    // A file that is not an id is an error, and not a new id.
    std::fs::write(dir.path().join("local/HOST"), b"short").unwrap();
    assert!(DirHome::new(&dir.path().join("local")).host().is_err());
}
