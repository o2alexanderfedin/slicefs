//! Faults of the journal of a branch, on a journal in RAM (INT-04).

use std::sync::Arc;
use storage::ErrorKind;
use storage::mem::Op;
use storage::mem_shared::MemShared;
use storage_engine::conformance::{MemHome, VirtualClock};
use storage_engine::{BranchLog, OpenOptions, Store};

fn world() -> (Store, Arc<VirtualClock>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m, std::env::temp_dir());
    let clock = Arc::new(VirtualClock::default());
    s.clock = clock.clone();
    (s, clock)
}

fn open(s: &Store, home: &MemHome) -> (storage_engine::Writer, BranchLog) {
    BranchLog::open_with(s, "b", home, &OpenOptions::default()).unwrap()
}

fn records(log: &BranchLog) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    log.replay(&mut |_, r| {
        out.push(r.to_vec());
        Ok(())
    })
    .unwrap();
    out
}

#[test]
fn a_torn_journal_tail_replays_only_synced_records() {
    let (s, _) = world();
    let home = MemHome::new(1);
    let (w, log) = open(&s, &home);
    for r in [b"r1", b"r2", b"r3"] {
        log.append(r).unwrap();
    }
    log.sync().unwrap();
    for r in [b"r4", b"r5"] {
        log.append(r).unwrap();
    }
    // The process is killed and the machine loses what it did not sync.
    drop((w, log));
    home.mem("b").crash(true);
    let (_w, log) = open(&s, &home);
    assert_eq!(records(&log), [b"r1", b"r2", b"r3"]);
}

#[test]
fn a_failed_journal_sync_fails_every_later_change_until_reopen() {
    let (s, _) = world();
    let home = MemHome::new(1);
    let (w, log) = open(&s, &home);
    log.append(b"r1").unwrap();
    log.sync().unwrap();
    log.append(b"r2").unwrap();
    // The fault is queued after the open, so that its note did not use it.
    home.mem("b").fail(Op::JournalSync, ErrorKind::Io, false);
    assert!(log.sync().is_err(), "the failed sync is an error");
    // A later sync does not say Ok for the record that was lost.
    assert!(log.append(b"r3").is_err());
    assert!(log.sync().is_err());
    assert!(log.sync().is_err());
    // The machine comes back: what was synced is there, and all works.
    drop((w, log));
    home.mem("b").crash(false);
    let (_w, log) = open(&s, &home);
    assert_eq!(records(&log), [b"r1"]);
    log.append(b"r4").unwrap();
    log.sync().unwrap();
    assert_eq!(records(&log), [b"r1", b"r4"]);
}

#[test]
fn another_home_had_the_branch_so_the_journal_is_set_aside() {
    let (s, _) = world();
    let (h1, h2) = (MemHome::new(1), MemHome::new(2));
    let (w, log) = open(&s, &h1);
    let a = log.append(b"a").unwrap();
    let root = w.put(b"has a").unwrap();
    log.commit(&w, root, 0, b"", Some(a)).unwrap();
    // A record that no commit has. The process is killed.
    log.append(b"b").unwrap();
    log.sync().unwrap();
    drop((w, log));
    // Home 2 takes the branch from the last commit, and commits.
    let (w, log2) = open(&s, &h2);
    assert!(records(&log2).is_empty() && log2.set_aside().is_none());
    let c = log2.append(b"c").unwrap();
    let root2 = w.put(b"of home 2").unwrap();
    log2.commit(&w, root2, 0, b"", Some(c)).unwrap();
    w.close().unwrap();
    drop(log2);
    // Home 1 comes back: its record must not go onto the branch.
    let (w, log) = open(&s, &h1);
    assert!(log.set_aside().is_some(), "the journal was set aside");
    assert!(records(&log).is_empty(), "no record of home 1 is replayed");
    assert_eq!(w.head().unwrap().root, root2);
}

/// A home that keeps what each `journal` call got.
struct Spy {
    home: MemHome,
    got: std::sync::Mutex<Vec<(storage::Gather, Arc<dyn storage::JournalClock>)>>,
}

impl storage_engine::LogHome for Spy {
    fn lock(&self, key: &str) -> storage_engine::Result<storage_engine::Locked> {
        self.home.lock(key)
    }

    fn journal(
        &self,
        key: &str,
        gather: storage::Gather,
        clock: Arc<dyn storage::JournalClock>,
    ) -> storage_engine::Result<Arc<dyn storage::Journal>> {
        self.got.lock().unwrap().push((gather, clock.clone()));
        self.home.journal(key, gather, clock)
    }

    fn set_aside(&self, key: &str) -> storage_engine::Result<String> {
        self.home.set_aside(key)
    }

    fn ids(&self) -> storage_engine::HostIds {
        self.home.ids()
    }
}

#[test]
fn the_journal_gets_the_wait_of_the_tuning_and_the_clock_of_the_store() {
    use std::time::Duration;
    use storage_engine::{Clock, TICK};
    let (mut s, clock) = world();
    let gather = storage::Gather { cap: Duration::from_millis(5), divisor: 4, arm_after: 3 };
    s.t.journal_gather = gather;
    let spy = Spy { home: MemHome::new(1), got: Default::default() };
    let (_w, _log) = BranchLog::open_with(&s, "b", &spy, &OpenOptions::default()).unwrap();
    let got = spy.got.lock().unwrap();
    assert!(!got.is_empty(), "the open made no journal");
    for (g, c) in got.iter() {
        assert_eq!(*g, gather);
        clock.sleep(Duration::from_secs(7));
        assert_eq!(c.now(), clock.now(), "the journal reads the clock of the store");
        // A wait of the journal goes in slices of the clock of the store.
        assert_eq!(c.wait().slice(Duration::from_secs(1)), TICK);
    }
}
