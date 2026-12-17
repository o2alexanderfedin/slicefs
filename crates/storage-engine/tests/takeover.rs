//! The takeover of a branch by the machine that had it (issue #313).

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use storage::SharedDir;
use storage_engine::{BranchLog, Clock, DirHome, HostIds, ManualClock, OpenOptions, Store, Tuning, Verdict};

/// The id of the store of these tests.
const STORE: [u8; 16] = [0x5e; 16];

fn dir_store(dir: &Path, t: Tuning) -> Store {
    let d = Arc::new(SharedDir::open(&dir.join("store")).unwrap());
    let mut s = Store::new(d.clone(), d, dir.join("scratch"));
    std::fs::create_dir_all(&s.scratch).unwrap();
    s.t = t;
    s
}

/// Options that fail the test when an open waits, and that note each dead
/// writer that the open takes the branch from.
fn no_wait() -> (OpenOptions, Arc<Mutex<Vec<Verdict>>>) {
    let dead = Arc::new(Mutex::new(Vec::new()));
    let log = dead.clone();
    let opts = OpenOptions {
        store_id: Some(STORE),
        on_wait: Some(Arc::new(|_| panic!("the open waited"))),
        on_dead: Some(Arc::new(move |_, _, v| log.lock().unwrap().push(v))),
        ..OpenOptions::default()
    };
    (opts, dead)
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
    // A host with a boot id and NO machine id: row 1 needs none.
    let home = || DirHome::with_ids(&local, HostIds::new(None, Some([7; 16])));
    let (opts, dead) = no_wait();
    let (w, log) = BranchLog::open_with(&s, "b", &home(), &opts).unwrap();
    let a = log.append(b"a").unwrap();
    let root = w.put(b"one").unwrap();
    let commit = log.commit(&w, root, 0, b"", Some(a)).unwrap();
    // A killed process: the lock goes, and the lease stays, with its marker.
    let marker = dir.path().join("store").join("lease").join(w.id().to_string());
    drop((w, log));
    assert!(dead.lock().unwrap().is_empty(), "the branch had no lease");
    assert!(marker.exists(), "the marker of the writer is there");
    // The no-wait check is the hook of `no_wait()`: it panics when the open waits.
    let (w, _log) = BranchLog::open_with(&s, "b", &home(), &opts).unwrap();
    assert_eq!(*dead.lock().unwrap(), vec![Verdict::SameKernel]);
    // The takeover knows that the old writer is dead: no collector needs to wait for `expire` to see it.
    assert!(!marker.exists(), "the marker of the dead writer is gone");
    assert_eq!(w.head().unwrap().root, commit.root);
}

mod virtual_time {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use storage::mem_shared::MemShared;
    use storage_engine::conformance::{MemHome, VirtualClock};
    use storage_engine::{
        BranchLog, Clock, Error, HostIds, OpenOptions, Reader, Store, Verdict, WaitInfo, Writer, object_id,
    };

    use super::STORE;

    fn world() -> (Store, Arc<VirtualClock>) {
        let m = Arc::new(MemShared::new());
        let mut s = Store::new(m.clone(), m, std::env::temp_dir());
        let clock = Arc::new(VirtualClock::default());
        s.clock = clock.clone();
        (s, clock)
    }

    type Opened = (Writer, BranchLog);

    /// An open with the id of the store that the tests share.
    fn open(s: &Store, home: &MemHome, opts: &OpenOptions) -> Result<Opened, Error> {
        let opts = OpenOptions {
            store_id: opts.store_id.or(Some(STORE)),
            ..opts.clone()
        };
        BranchLog::open_with(s, "b", home, &opts)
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

    /// The old writer, then an open on the same home: the verdicts it gave.
    type Told = Arc<Mutex<Vec<Verdict>>>;
    type Seen = Arc<Mutex<Vec<WaitInfo>>>;

    fn dead_ones() -> (OpenOptions, Told, Seen) {
        let (opts, seen) = watching();
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = told.clone();
        let opts = OpenOptions {
            on_dead: Some(Arc::new(move |_, _, v| log.lock().unwrap().push(v))),
            ..opts
        };
        (opts, told, seen)
    }

    #[test]
    fn a_dead_writer_of_the_same_kernel_and_lock_is_taken_at_once() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let commit = crashed(&s, &home);
        let (opts, told, seen) = dead_ones();
        let (w, _log) = open(&s, &home, &opts).unwrap();
        assert_eq!(clock.now(), Duration::ZERO, "no wait");
        assert!(seen.lock().unwrap().is_empty(), "no on_wait");
        assert_eq!(*told.lock().unwrap(), vec![Verdict::SameKernel]);
        assert_eq!(w.head().unwrap().root, commit.root);
    }

    #[test]
    fn a_dead_writer_with_no_machine_id_is_taken_at_once() {
        let (s, clock) = world();
        let home = MemHome::new(1).without_machine();
        let commit = crashed(&s, &home);
        let (opts, told, seen) = dead_ones();
        let (w, _log) = open(&s, &home, &opts).unwrap();
        assert_eq!(clock.now(), Duration::ZERO, "no wait");
        assert!(seen.lock().unwrap().is_empty(), "no on_wait");
        assert_eq!(*told.lock().unwrap(), vec![Verdict::SameKernel]);
        assert_eq!(w.head().unwrap().root, commit.root);
    }

    #[test]
    fn a_missing_boot_id_waits_for_expire() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        // The same files and journals, but this host has no ids at all: no proof.
        let blind = home.with_boot(1).without_ids();
        let (opts, told, _) = dead_ones();
        let _ = open(&s, &blind, &opts).unwrap();
        assert!(told.lock().unwrap().is_empty());
        assert!(clock.now() >= s.t.expire, "{:?}", clock.now());
    }

    #[test]
    fn another_machine_waits_for_expire() {
        let (s, clock) = world();
        let commit = crashed(&s, &MemHome::new(1));
        let (opts, _) = watching();
        let (w, _log) = open(&s, &MemHome::new(2), &opts).unwrap();
        assert_eq!(w.head().unwrap().root, commit.root);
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
        // A copy of the folder has another lock file: no proof, so it waits.
        let e = clock.beside(live, || open(&s, &copy, &OpenOptions::default()));
        assert!(matches!(e, Err(Error::BranchBusy)), "{:?}", e.map(|_| ()));
        assert!(clock.now() <= s.t.renew + 2 * s.t.poll, "{:?}", clock.now());
        // The first writer goes on.
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
    }

    #[test]
    fn a_restart_waits_one_renew_then_takes_over() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let commit = crashed(&s, &home);
        let (opts, told, seen) = dead_ones();
        // The same machine after a restart: another boot id.
        let (w, _log) = open(&s, &home.with_boot(99), &opts).unwrap();
        let waited = clock.now();
        assert!(waited >= s.t.renew + s.t.poll, "{waited:?}");
        assert!(waited <= s.t.renew + 2 * s.t.poll, "{waited:?}");
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|i| i.most == s.t.renew + s.t.poll));
        assert_eq!(*told.lock().unwrap(), vec![Verdict::Restarted]);
        assert_eq!(w.head().unwrap().root, commit.root);
    }

    #[test]
    fn a_live_clone_with_the_same_machine_id_is_not_evicted() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let (w, log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let w = Arc::new(w);
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
        // A clone: the same machine id, another boot, and its own journals.
        let clone = MemHome::new(1).with_boot(2);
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
        let (opts, told, _) = dead_ones();
        let e = clock.beside(live, || open(&s, &clone, &opts));
        assert!(matches!(e, Err(Error::BranchBusy)), "{:?}", e.map(|_| ()));
        assert!(clock.now() <= s.t.renew + 2 * s.t.poll, "{:?}", clock.now());
        assert!(told.lock().unwrap().is_empty(), "no takeover");
        // The live writer goes on.
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
    }

    /// An open that waits for `expire`, as it does for a lease with no proof.
    fn waits_for_expire(s: &Store, clock: &VirtualClock, home: &MemHome, opts: &OpenOptions) {
        let (opts2, told, _) = dead_ones();
        let opts2 = OpenOptions { store_id: opts.store_id, ..opts2 };
        let _ = open(s, home, &opts2).unwrap();
        assert!(told.lock().unwrap().is_empty(), "no proof, so no verdict");
        assert!(clock.now() >= s.t.expire, "{:?}", clock.now());
    }

    #[test]
    fn a_machine_id_on_one_side_only_waits_for_expire() {
        // The old writer had a machine id, the opener has none.
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        waits_for_expire(&s, &clock, &home.with_boot(2).without_machine(), &OpenOptions::default());
        // The old writer had none, the opener has one.
        let (s, clock) = world();
        let home = MemHome::new(1).without_machine();
        crashed(&s, &home);
        let other = home.with_boot(2).with_ids(HostIds::new(Some([1; 16]), Some([2; 16])));
        waits_for_expire(&s, &clock, &other, &OpenOptions::default());
    }

    #[test]
    fn no_store_id_waits_for_expire() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        // An open with no store id has no proof: the lease is waited for.
        let (opts, told, _) = dead_ones();
        let opts = OpenOptions { store_id: None, ..opts };
        let _ = BranchLog::open_with(&s, "b", &home, &opts).unwrap();
        assert!(told.lock().unwrap().is_empty());
        assert!(clock.now() >= s.t.expire, "{:?}", clock.now());
    }

    #[test]
    fn a_lease_with_no_proof_waits_for_expire() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        // The old writer opened with no store id: its lease has no proof.
        let (w, log) = BranchLog::open_with(&s, "b", &home, &OpenOptions::default()).unwrap();
        drop((w, log));
        waits_for_expire(&s, &clock, &home, &OpenOptions::default());
    }

    // ── The delete paths: the same rule, with the journal lock held ─────────

    fn end_dead_on(s: &Store, branches: &[&str], home: &MemHome, opts: &OpenOptions) -> Vec<bool> {
        BranchLog::end_dead_leases(s, branches, home, Some(STORE), opts.on_wait.clone()).unwrap()
    }

    #[test]
    fn end_dead_leases_after_a_restart_watches_one_renew() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        let (opts, seen) = watching();
        let ended = end_dead_on(&s, &["b"], &home.with_boot(7), &opts);
        assert_eq!(ended, vec![true]);
        let waited = clock.now();
        assert!(waited >= s.t.renew + s.t.poll && waited <= s.t.renew + 2 * s.t.poll, "{waited:?}");
        assert!(!seen.lock().unwrap().is_empty());
        assert!(!s.branch_leased("b").unwrap(), "the lease is gone");
        s.delete_branch("b").unwrap();
    }

    #[test]
    fn end_dead_leases_leaves_a_lease_of_another_machine() {
        let (s, clock) = world();
        crashed(&s, &MemHome::new(1));
        let ended = end_dead_on(&s, &["b"], &MemHome::new(2), &OpenOptions::default());
        assert_eq!(ended, vec![false]);
        assert_eq!(clock.now(), Duration::ZERO, "row 3 makes no wait in the delete paths");
        assert!(s.branch_leased("b").unwrap());
    }

    #[test]
    fn end_dead_leases_leaves_a_live_clone() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let (w, log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let w = Arc::new(w);
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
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
        let clone = MemHome::new(1).with_boot(2);
        let ended = clock.beside(live, || end_dead_on(&s, &["b"], &clone, &OpenOptions::default()));
        assert_eq!(ended, vec![false]);
        assert!(s.branch_leased("b").unwrap(), "the live writer keeps its lease");
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
    }

    /// The rule of `slicefs gc` (row 1 only): a live writer that does not
    /// renew (the target of `rehash`, `seed`), seen from another boot with the
    /// same machine id (a clone), keeps its lease, and no watch is made. The
    /// watch of `end_dead_leases` would end it.
    #[test]
    fn end_dead_leases_now_leaves_a_writer_of_another_boot() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let (w, log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
        let clone = MemHome::new(1).with_boot(2);
        let ended = BranchLog::end_dead_leases_now(&s, &["b"], &clone, Some(STORE)).unwrap();
        assert_eq!(ended, vec![false]);
        assert_eq!(clock.now(), Duration::ZERO, "no watch");
        assert!(s.branch_leased("b").unwrap(), "the live writer keeps its lease");
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
        // The old rule ends it after the watch.
        assert_eq!(end_dead_on(&s, &["b"], &clone, &OpenOptions::default()), vec![true]);
    }

    /// Row 1 still ends a dead lease at once with the rule of `slicefs gc`.
    #[test]
    fn end_dead_leases_now_ends_a_dead_lease_of_this_kernel() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        crashed(&s, &home);
        assert_eq!(BranchLog::end_dead_leases_now(&s, &["b"], &home, Some(STORE)).unwrap(), vec![true]);
        assert_eq!(clock.now(), Duration::ZERO);
        assert!(!s.branch_leased("b").unwrap());
    }

    #[test]
    fn end_dead_leases_watches_once_for_many() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        for name in ["b1", "b2", "b3"] {
            let (w, log) = BranchLog::open_with(&s, name, &home, &OpenOptions { store_id: Some(STORE), ..OpenOptions::default() }).unwrap();
            let a = log.append(b"a").unwrap();
            let root = w.put(name.as_bytes()).unwrap();
            log.commit(&w, root, 0, b"", Some(a)).unwrap();
        }
        let ended = end_dead_on(&s, &["b1", "b2", "b3"], &home.with_boot(7), &OpenOptions::default());
        assert_eq!(ended, vec![true, true, true]);
        // One window for all of them: not three.
        assert!(clock.now() <= s.t.renew + 2 * s.t.poll, "{:?}", clock.now());
        assert!(clock.now() >= s.t.renew + s.t.poll, "{:?}", clock.now());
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
    /// WR-01 of the Phase 41 review: a live clone (the same machine id,
    /// another boot) whose renewals land 3 s late is not evicted. Its renew
    /// thread starts a renewal `renew_every` after the last one ended, and the
    /// calls of a renewal take 3 s before the record changes.
    #[test]
    fn a_live_clone_whose_renewals_land_late_is_not_evicted() {
        let (s, clock) = world();
        let home = MemHome::new(1);
        let (w, log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let w = Arc::new(w);
        let a = log.append(b"a").unwrap();
        let root = w.put(b"data").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
        let clone = MemHome::new(1).with_boot(2);
        // The writer has just renewed: the worst time for the watch.
        w.renew().unwrap();
        let late = Duration::from_secs(3).as_nanos() as u64;
        let every = s.t.renew_every().as_nanos() as u64;
        let start = Arc::new(AtomicU64::new(every));
        let live = {
            let (w, start) = (w.clone(), start.clone());
            move |now: Duration| {
                let now = now.as_nanos() as u64;
                if now >= start.load(Ordering::SeqCst) + late {
                    w.renew().unwrap();
                    start.store(now + every, Ordering::SeqCst);
                }
            }
        };
        let (opts, told, _) = dead_ones();
        let e = clock.beside(live, || open(&s, &clone, &opts));
        assert!(matches!(e, Err(Error::BranchBusy)), "the live clone was evicted: {:?}", e.map(|_| ()));
        assert!(told.lock().unwrap().is_empty(), "no takeover");
        let a = log.append(b"b").unwrap();
        let root = w.put(b"more").unwrap();
        log.commit(&w, root, 0, b"", Some(a)).unwrap();
    }

    /// Values whose swaps of tags (`Space::Name`) wait at a gate until the
    /// test opens it. `entered` gets one message for each swap that waits.
    struct GatedNames {
        inner: Arc<MemShared>,
        open: Mutex<bool>,
        opened: std::sync::Condvar,
        entered: Mutex<std::sync::mpsc::Sender<()>>,
    }

    /// No wait of these tests is longer than this.
    const LIMIT: Duration = Duration::from_secs(60);

    impl GatedNames {
        fn open_gate(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }
    }

    impl storage::Values for GatedNames {
        fn get(&self, space: storage::Space, key: &str) -> storage::Result<Option<(Vec<u8>, storage::Version)>> {
            self.inner.get(space, key)
        }
        fn swap(&self, space: storage::Space, key: &str, expected: Option<&storage::Version>, new: &[u8]) -> storage::Result<storage::Version> {
            if space == storage::Space::Name {
                let _ = self.entered.lock().unwrap().send(());
                let open = self.open.lock().unwrap();
                let (open, _) = self.opened.wait_timeout_while(open, LIMIT, |o| !*o).unwrap();
                assert!(*open, "the test opens the gate");
            }
            self.inner.swap(space, key, expected, new)
        }
        fn remove(&self, space: storage::Space, key: &str) -> storage::Result<()> {
            storage::Values::remove(&*self.inner, space, key)
        }
        fn remove_if(&self, space: storage::Space, key: &str, version: &storage::Version) -> storage::Result<()> {
            self.inner.remove_if(space, key, version)
        }
        fn list(&self, space: storage::Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
            self.inner.list(space, prefix, after, limit)
        }
    }

    /// WR-01 of the Phase 41 review: a renewal does not wait behind the tag
    /// call of a publish (a backend call on another key). While the tag call
    /// of the branch writer waits, a renewal swaps the lease record.
    #[test]
    fn a_renewal_does_not_wait_behind_a_tag_call() {
        let m = Arc::new(MemShared::new());
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let gated = Arc::new(GatedNames { inner: m.clone(), open: Mutex::new(false), opened: std::sync::Condvar::new(), entered: Mutex::new(entered) });
        let s = Store::new(m, gated.clone(), std::env::temp_dir());
        let home = MemHome::new(1);
        let (w, _log) = open(&s, &home, &OpenOptions::default()).unwrap();
        let w = Arc::new(w);
        let root = w.put(b"data").unwrap();
        let publisher = {
            let w = w.clone();
            std::thread::spawn(move || w.publish("t1", root, 0, b""))
        };
        entered_rx.recv_timeout(LIMIT).expect("the publish makes its tag");
        let before = s.values.get(storage::Space::Branch, "b").unwrap().unwrap().1;
        let (done, done_rx) = std::sync::mpsc::channel();
        let renewer = {
            let w = w.clone();
            std::thread::spawn(move || {
                let r = w.renew();
                let _ = done.send(());
                r
            })
        };
        // A renewal that waits behind the tag call ends only when the gate opens.
        // real time: watchdog: the bound of the wait for the renewal; the test fails on a false renewed
        let renewed = done_rx.recv_timeout(Duration::from_secs(10)).is_ok();
        let after = s.values.get(storage::Space::Branch, "b").unwrap().unwrap().1;
        gated.open_gate();
        renewer.join().unwrap().unwrap();
        let tag = publisher.join().unwrap().unwrap();
        assert!(renewed, "the renewal waited behind the tag call");
        assert_ne!(before, after, "the renewal changed the lease record while the tag call waited");
        assert_eq!(s.tag("t1").unwrap(), tag);
        // The lease forgot the tag: a takeover finishes nothing.
        w.renew().unwrap();
    }
}

/// Copies a directory and all that is in it.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

fn quick() -> Tuning {
    Tuning {
        renew: Duration::from_millis(200),
        poll: Duration::from_millis(50),
        expire: Duration::from_secs(1),
        ..Tuning::default()
    }
}

fn ids(boot: u8) -> HostIds {
    HostIds::new(Some([1; 16]), Some([boot; 16]))
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A test on a [`ManualClock`] that waits on
/// another thread has one, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: watchdog: the bound of a hung test
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// What the open of a copy of the journal folder does with a live and a dead
/// writer of the original: it never counts as the same kernel and file. The
/// store, the renew thread and the opens run on one `ManualClock`.
#[test]
fn a_copied_journal_folder_waits_for_expire() {
    let _dog = watchdog("a_copied_journal_folder_waits_for_expire", Duration::from_secs(120));
    let clock = ManualClock::new();
    let dir = tempfile::tempdir().unwrap();
    let mut s = dir_store(dir.path(), quick());
    s.clock = clock.clone();
    let (local, copy) = (dir.path().join("local"), dir.path().join("copy"));
    let (opts, told) = {
        let (o, t) = no_wait();
        (OpenOptions { on_wait: None, ..o }, t)
    };
    let (w, log) = BranchLog::open_with(&s, "b", &DirHome::with_ids(&local, ids(7)), &opts).unwrap();
    let a = log.append(b"a").unwrap();
    let root = w.put(b"one").unwrap();
    log.commit(&w, root, 0, b"", Some(a)).unwrap();
    copy_dir(&local, &copy);
    // The writer lives and renews: the open from the copy is busy, not a takeover.
    // The renew thread has a track before the test moves the clock, so each
    // step of the clock waits until its renewal is done.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let w = Arc::new(w);
    let (ready, started) = mpsc::channel();
    let renewer = {
        let (w, stop, clock) = (w.clone(), stop.clone(), clock.clone());
        std::thread::Builder::new()
            .name("renewer".into())
            .spawn(move || {
                let _track = clock.track("renewer");
                ready.send(()).unwrap();
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    w.renew().unwrap();
                    clock.sleep(Duration::from_millis(50));
                }
            })
            .unwrap()
    };
    started.recv().unwrap();
    let waits = Arc::new(Mutex::new(0usize));
    let counting = {
        let waits = waits.clone();
        OpenOptions { on_wait: Some(Arc::new(move |_| *waits.lock().unwrap() += 1)), ..opts.clone() }
    };
    let e = clock.drive(s.t.poll, s.t.expire * 4, || BranchLog::open_with(&s, "b", &DirHome::with_ids(&copy, ids(7)), &counting));
    assert!(matches!(e, Err(storage_engine::Error::BranchBusy)), "{:?}", e.map(|_| ()));
    // No count of looks here: a live writer can renew before the first look.
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    // The renew thread sleeps on the clock: one more step wakes it, and it sees the flag.
    clock.advance(Duration::from_millis(50));
    renewer.join().unwrap();
    // The writer dies: the copy waits the whole `expire`, and it is no row 1.
    drop((w, log));
    let start = clock.now();
    *waits.lock().unwrap() = 0;
    let (_w, _log) = clock.drive(s.t.poll, s.t.expire * 4, || BranchLog::open_with(&s, "b", &DirHome::with_ids(&copy, ids(7)), &counting)).unwrap();
    assert!(clock.now() - start >= s.t.expire, "{:?}", clock.now() - start);
    assert!(*waits.lock().unwrap() > 0);
    assert!(told.lock().unwrap().is_empty(), "no verdict for a copy");
}

/// The store is on a `ManualClock`: the watch of one renew and one poll is
/// checked in virtual time, not in wall time.
#[test]
fn a_restart_is_taken_over_on_a_dir_home() {
    let _dog = watchdog("a_restart_is_taken_over_on_a_dir_home", Duration::from_secs(120));
    let clock = ManualClock::new();
    let dir = tempfile::tempdir().unwrap();
    let t = Tuning {
        renew: Duration::from_secs(1),
        poll: Duration::from_millis(100),
        expire: Duration::from_secs(60),
        ..Tuning::default()
    };
    let mut s = dir_store(dir.path(), t);
    s.clock = clock.clone();
    let local = dir.path().join("local");
    let (opts, dead) = no_wait();
    let (w, log) = BranchLog::open_with(&s, "b", &DirHome::with_ids(&local, ids(7)), &opts).unwrap();
    let a = log.append(b"a").unwrap();
    let root = w.put(b"one").unwrap();
    let commit = log.commit(&w, root, 0, b"", Some(a)).unwrap();
    drop((w, log));
    // The machine restarted: the same machine id, another boot id. The watch of
    // one renew and one poll is the wait that is allowed.
    let waits = Arc::new(Mutex::new(0usize));
    let counting = {
        let waits = waits.clone();
        OpenOptions { on_wait: Some(Arc::new(move |i| {
            assert_eq!(i.most, Duration::from_millis(1100));
            *waits.lock().unwrap() += 1;
        })), ..opts }
    };
    let start = clock.now();
    let (w, _log) = clock.drive(s.t.poll, s.t.expire * 2, || BranchLog::open_with(&s, "b", &DirHome::with_ids(&local, ids(8)), &counting)).unwrap();
    let used = clock.now() - start;
    assert!(used >= s.t.renew + s.t.poll, "the open watched one renew and one poll: {used:?}");
    assert!(used < s.t.expire, "the open did not wait for expire: {used:?}");
    assert!(*waits.lock().unwrap() > 0);
    assert_eq!(*dead.lock().unwrap(), vec![Verdict::Restarted]);
    assert_eq!(w.head().unwrap().root, commit.root);
}

/// The flock lives as long as the writer, not only as long as the journal
/// object: a writer with a live lease must keep it, else a second open on the
/// same kernel would take the branch as a dead writer's.
#[test]
fn the_journal_lock_lives_as_long_as_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let s = dir_store(dir.path(), quick());
    let local = dir.path().join("local");
    let (opts, _) = no_wait();
    let home = || DirHome::with_ids(&local, ids(7));
    let (w, log) = BranchLog::open_with(&s, "b", &home(), &opts).unwrap();
    drop(log);
    let e = BranchLog::open_with(&s, "b", &home(), &opts);
    assert!(matches!(e, Err(storage_engine::Error::BranchBusy)), "{:?}", e.map(|_| ()));
    drop(w);
    // The writer is gone: row 1, at once.
    let (_w, _log) = BranchLog::open_with(&s, "b", &home(), &opts).unwrap();
}

// ── The delete paths on a real directory ───────────────────────────────────

fn dead_writer(s: &Store, local: &Path) {
    let (opts, _) = no_wait();
    let (w, log) = BranchLog::open_with(s, "b", &DirHome::with_ids(local, ids(7)), &opts).unwrap();
    let a = log.append(b"a").unwrap();
    let root = w.put(b"one").unwrap();
    log.commit(&w, root, 0, b"", Some(a)).unwrap();
}

#[test]
fn end_dead_leases_ends_a_dead_lease_of_this_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let s = dir_store(dir.path(), quick());
    let local = dir.path().join("local");
    dead_writer(&s, &local);
    assert!(s.branch_leased("b").unwrap());
    // A wait (a look at the record) would call the printer: row 1 makes none.
    let no_wait: storage_engine::OnWait = Arc::new(|_| panic!("the call waited"));
    let ended = BranchLog::end_dead_leases(&s, &["b"], &DirHome::with_ids(&local, ids(7)), Some(STORE), Some(no_wait)).unwrap();
    assert_eq!(ended, vec![true]);
    assert!(!s.branch_leased("b").unwrap());
    let markers = std::fs::read_dir(dir.path().join("store").join("lease")).map_or(0, Iterator::count);
    assert_eq!(markers, 0, "the marker of the dead writer is gone with its lease");
    s.delete_branch("b").unwrap();
}

#[test]
fn end_dead_leases_leaves_a_live_writer() {
    let dir = tempfile::tempdir().unwrap();
    let s = dir_store(dir.path(), quick());
    let local = dir.path().join("local");
    let (opts, _) = no_wait();
    let (_w, _log) = BranchLog::open_with(&s, "b", &DirHome::with_ids(&local, ids(7)), &opts).unwrap();
    let ended = BranchLog::end_dead_leases(&s, &["b"], &DirHome::with_ids(&local, ids(7)), Some(STORE), None).unwrap();
    assert_eq!(ended, vec![false], "the journal lock of a live writer is busy");
    assert!(s.branch_leased("b").unwrap());

}

#[test]
fn end_dead_leases_takes_no_lock_for_a_free_branch() {
    let dir = tempfile::tempdir().unwrap();
    let s = dir_store(dir.path(), quick());
    let (local, other) = (dir.path().join("local"), dir.path().join("other"));
    let (opts, _) = no_wait();
    let (w, log) = BranchLog::open_with(&s, "b", &DirHome::with_ids(&local, ids(7)), &opts).unwrap();
    drop(log);
    w.close().unwrap();
    // A free branch, and a branch that is not there: true, and no lock file.
    let ended = BranchLog::end_dead_leases(&s, &["b", "missing"], &DirHome::with_ids(&other, ids(7)), Some(STORE), None).unwrap();
    assert_eq!(ended, vec![true, true]);
    assert!(!other.exists(), "no lock file and no folder for a branch with no lease");
}
