//! An in-memory journal with fault switches, for tests.
//!
//! | Fault | Switch |
//! |---|---|
//! | failed sync | [`MemStore::fail`] on a sync, not applied |
//! | lost answer | [`MemStore::fail`] with Ambiguous, applied |
//! | unsynced data is dropped | [`MemStore::crash`] |

use crate::{ErrorKind, Journal, Lsn, Result, StoreError};
use std::collections::VecDeque;
use std::sync::Mutex;

/// The calls that can fail on demand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Append,
    JournalSync,
    JournalRead,
    DropBefore,
}

/// What a crash does with a thing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sync {
    /// No sync came after it.
    Dirty,
    /// A failed sync dropped it. No later sync makes it durable.
    Lost,
    Durable,
}

impl Sync {
    fn synced(&mut self, ok: bool) {
        if *self == Sync::Dirty {
            *self = if ok { Sync::Durable } else { Sync::Lost };
        }
    }
}

#[derive(Default)]
struct State {
    faults: VecDeque<(Op, ErrorKind, bool)>,
    log: VecDeque<(u64, Vec<u8>, Sync)>,
    floor: u64,
    next: u64,
}

impl State {
    /// Ends a barrier or a sync.
    fn sync(&mut self, op: Op, ok: bool) {
        if op == Op::JournalSync {
            self.log.iter_mut().for_each(|r| r.2.synced(ok));
        }
    }
}

/// The journal.
pub struct MemStore {
    state: Mutex<State>,
}

impl MemStore {
    /// An empty store.
    pub fn new() -> Result<Self> {
        Ok(MemStore {
            state: Mutex::default(),
        })
    }

    /// The next call of `op` gives an error of `kind`. `applied`: its work is
    /// done all the same. A barrier or a sync that is not applied loses the
    /// data that it should have made durable. Faults of one op queue up.
    pub fn fail(&self, op: Op, kind: ErrorKind, applied: bool) {
        let mut s = self.state.lock().unwrap();
        s.faults.push_back((op, kind, applied));
    }

    /// Drops the records that are not durable. `torn` has no effect: it was
    /// for packs, and the callers still give it.
    pub fn crash(&self, _torn: bool) {
        let mut s = self.state.lock().unwrap();
        // A file is cut at the first record that is not right.
        if let Some(i) = s.log.iter().position(|r| r.2 != Sync::Durable) {
            s.next = s.log[i].0;
            s.log.truncate(i);
        }
    }

    /// Runs a call with its fault, if there is one.
    fn run<T>(
        &self,
        op: Op,
        name: &'static str,
        f: impl FnOnce(&mut State) -> Result<T>,
    ) -> Result<T> {
        let mut s = self.state.lock().unwrap();
        let fault = s.faults.iter().position(|(o, ..)| *o == op);
        match fault.and_then(|i| s.faults.remove(i)) {
            None => f(&mut s),
            Some((_, kind, true)) => {
                f(&mut s)?;
                Err(StoreError::with(kind, name, "the test says so"))
            }
            Some((_, kind, false)) => {
                s.sync(op, false);
                Err(StoreError::with(kind, name, "the test says so"))
            }
        }
    }
}

impl Journal for MemStore {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        self.run(Op::Append, "append", |s| {
            journal_good(s, "append")?;
            let lsn = s.next;
            s.log.push_back((lsn, rec.to_vec(), Sync::Dirty));
            s.next += 1;
            Ok(Lsn(lsn))
        })
    }

    fn sync(&self) -> Result<()> {
        self.run(Op::JournalSync, "sync", |s| {
            journal_good(s, "sync")?;
            s.sync(Op::JournalSync, true);
            Ok(())
        })
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        // `f` can call the journal.
        let all = self.run(Op::JournalRead, "journal.read", |s| {
            let from = s.log.iter().filter(|r| r.0 >= from.0);
            Ok(from.map(|r| (r.0, r.1.clone())).collect::<Vec<_>>())
        })?;
        for (lsn, rec) in all {
            if !f(Lsn(lsn), &rec)? {
                break;
            }
        }
        Ok(())
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        self.run(Op::DropBefore, "drop_before", |s| {
            journal_good(s, "drop_before")?;
            s.log.retain(|r| r.0 >= l.0);
            s.floor = s.floor.max(l.0);
            s.next = s.next.max(s.floor);
            // The new file is synced.
            s.sync(Op::JournalSync, true);
            Ok(())
        })
    }
}

fn journal_good(s: &State, op: &'static str) -> Result<()> {
    match s.log.iter().any(|r| r.2 == Sync::Lost) {
        true => Err(StoreError::with(
            ErrorKind::Io,
            op,
            "an earlier sync failed",
        )),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(m: &MemStore) -> Vec<u64> {
        let mut out = Vec::new();
        Journal::read(m, Lsn(0), &mut |l, _| {
            out.push(l.0);
            Ok(true)
        })
        .unwrap();
        out
    }

    #[test]
    fn a_crash_drops_what_is_not_synced() {
        let m = MemStore::new().unwrap();
        m.append(b"1").unwrap();
        Journal::sync(&m).unwrap();
        m.append(b"2").unwrap();
        m.crash(false);
        assert_eq!(records(&m), [0]);
        assert_eq!(m.append(b"3").unwrap(), Lsn(1));
    }

    #[test]
    fn a_failed_sync_loses_the_data_also_when_a_later_one_is_asked_for() {
        let m = MemStore::new().unwrap();
        m.append(b"1").unwrap();
        m.fail(Op::JournalSync, ErrorKind::Io, false);
        Journal::sync(&m).unwrap_err();
        Journal::sync(&m).unwrap_err();
        m.append(b"2").unwrap_err();
        m.drop_before(Lsn(1)).unwrap_err();
        m.crash(false);
        assert_eq!(records(&m), []);
        // A crash ends the bad state.
        m.append(b"3").unwrap();
        Journal::sync(&m).unwrap();
    }
}
