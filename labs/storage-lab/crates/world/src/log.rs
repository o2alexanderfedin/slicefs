//! The log space. It is always `DirtyWindow`.
//!
//! - A crash drops the records after the last sync.
//! - A torn append tells the caller Ok. When no sync saves the record before
//!   a crash, the crash shows all records before it, then a prefix of it,
//!   and nothing after it. So a torn append makes no gap.
//! - The records of a failed sync count as clean: a later sync does not save
//!   them. A record that is appended after that and synced stays, so only
//!   such a fault can make a gap in the positions.

use crate::extents::Extents;
use crate::faults::Cond;
use crate::{FaultWorld, State};
use lab_facade::{ErrorKind, Fault, LogSpace, Lsn, Result, Space, StoreError};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Log {
    pub records: BTreeMap<u64, Arc<Extents>>,
    /// The position of the next record.
    next: u64,
    /// No new record gets a position below this one.
    floor: u64,
    /// Every record from here on is not saved.
    synced: u64,
    /// Earlier records that a failed sync did not save.
    lost: Vec<u64>,
    /// Records that are not saved and are torn, and how much of them a crash
    /// shows.
    torn: BTreeMap<u64, u64>,
}

impl Log {
    pub fn crash(&mut self) {
        let end = match self.torn.pop_first() {
            Some((at, cut)) => {
                if let Some(r) = self.records.get_mut(&at) {
                    *r = Arc::new(r.slice(0, cut));
                }
                at + 1
            }
            None => self.synced,
        };
        self.records.split_off(&end);
        for at in std::mem::take(&mut self.lost) {
            self.records.remove(&at);
        }
        self.torn.clear();
        let after_last = self.records.last_key_value().map_or(0, |(at, _)| at + 1);
        self.next = after_last.max(self.floor);
        self.synced = self.next;
    }
}

impl LogSpace for FaultWorld {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let op = "append";
        let mut s = self.step(Space::Log, op)?;
        s.fail(Space::Log, op, Cond::None)?;
        s.grow(op, rec.len() as u64)?;
        let torn = !rec.is_empty() && s.take(Space::Log, op, Fault::TornWrite);
        let data = s.payload.keep(rec)?;
        self.wrote(rec.len());
        let cut = torn.then(|| s.rng.below(data.len()));
        let log = &mut s.log;
        let at = log.next;
        log.records.insert(at, Arc::new(data));
        log.next += 1;
        if let Some(cut) = cut {
            log.torn.insert(at, cut);
        }
        Ok(Lsn(at))
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.sync_step(Space::Log, "sync")?;
        let failed = s.take(Space::Log, "sync", Fault::SyncFails);
        let log = &mut s.log;
        log.torn.clear();
        if failed {
            let lost = log.records.range(log.synced..).map(|(at, _)| *at);
            log.lost.extend(lost);
        }
        log.synced = log.next;
        if failed {
            return Err(StoreError::new(ErrorKind::Io, "sync"));
        }
        Ok(())
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        let op = "read";
        self.look(Space::Log, op)?
            .fail(Space::Log, op, Cond::None)?;
        let mut from = from.0;
        // One call makes one record wrong at most.
        let mut whole = true;
        loop {
            // `f` runs with no lock, so it may call the world.
            let (at, rec) = {
                let mut s = self.state();
                s.alive(op)?;
                let State { log, payload, .. } = &mut *s;
                let Some((at, data)) = log.records.range(from..).next() else {
                    return Ok(());
                };
                let (at, mut rec) = (*at, payload.read_small(data)?);
                if whole {
                    whole = !s.corrupt(Space::Log, op, &mut rec);
                }
                (at, rec)
            };
            self.read(rec.len());
            if !f(Lsn(at), &rec)? {
                return Ok(());
            }
            from = at + 1;
        }
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        let op = "drop_before";
        let mut s = self.step(Space::Log, op)?;
        s.fail(Space::Log, op, Cond::None)?;
        let log = &mut s.log;
        log.records = log.records.split_off(&l.0);
        log.lost.retain(|at| *at >= l.0);
        log.torn = log.torn.split_off(&l.0);
        log.floor = log.floor.max(l.0);
        log.next = log.next.max(l.0);
        log.synced = log.synced.max(l.0);
        Ok(())
    }
}

/// The name of a record, for `Faults::names` and `Faults::damage`.
pub(crate) fn name(at: u64) -> String {
    format!("{at:020}")
}
