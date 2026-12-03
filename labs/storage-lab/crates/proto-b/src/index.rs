//! The index of a session: id to location. It is derived from the tables of
//! the packs, so a crash may lose it.
//!
//! New entries are in a bounded map. A full map goes to a sorted run in a
//! scratch file. A newer entry hides an older one; a removal is a tombstone.

use crate::contract::Scratch;
use crate::pack::{ENTRY, Loc, entry, entry_of};
use crate::run::{Run, RunWriter};
use lab_facade::{ObjId, Result};
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;

/// More runs than this are merged into one.
const MAX_RUNS: usize = 6;
/// The entries that one step of a merge takes from each run.
const STEP: usize = 256;

pub struct Index {
    scratch: Arc<dyn Scratch>,
    cap: usize,
    mem: BTreeMap<ObjId, Option<Loc>>,
    /// The oldest first.
    runs: Vec<Run>,
}

/// Some entries in order, and where the next ones start (`None`: at the end).
type Part = (Vec<(ObjId, Loc)>, Option<ObjId>);

impl Index {
    /// An empty index with about `cap` entries in RAM.
    pub fn new(scratch: &Arc<dyn Scratch>, cap: usize) -> Self {
        Index {
            scratch: scratch.clone(),
            cap,
            mem: BTreeMap::new(),
            runs: Vec::new(),
        }
    }

    pub fn get(&self, id: &ObjId) -> Result<Option<Loc>> {
        if let Some(found) = self.mem.get(id) {
            return Ok(*found);
        }
        for run in self.runs.iter().rev() {
            if let Some(rec) = run.get(id)? {
                return Ok(entry_of(&rec).1);
            }
        }
        Ok(None)
    }

    /// Never fails, because it changes only the map. `room` comes before a
    /// batch.
    pub fn set(&mut self, id: &ObjId, loc: Option<Loc>) {
        if loc.is_none() && self.runs.is_empty() {
            self.mem.remove(id);
        } else {
            self.mem.insert(*id, loc);
        }
    }

    /// Moves a full map to a run. After an error no entry changed.
    pub fn room(&mut self) -> Result<()> {
        if self.mem.len() < self.cap {
            return Ok(());
        }
        let mut w = RunWriter::new(&self.scratch, ENTRY)?;
        for (id, loc) in &self.mem {
            w.push(&entry(id, loc.as_ref()))?;
        }
        w.finish()?;
        self.runs.push(w.done());
        self.mem.clear();
        if self.runs.len() > MAX_RUNS {
            self.merge()?;
        }
        Ok(())
    }

    fn merge(&mut self) -> Result<()> {
        let mut w = RunWriter::new(&self.scratch, ENTRY)?;
        let mut after = None;
        loop {
            let (part, next) = self.part(after.as_ref(), STEP)?;
            for (id, loc) in &part {
                w.push(&entry(id, Some(loc)))?;
            }
            match next {
                None => break,
                next => after = next,
            }
        }
        w.finish()?;
        self.runs = vec![w.done()];
        Ok(())
    }

    /// The next entries in order. A part can be empty when all of it was
    /// removed.
    fn part(&self, after: Option<&ObjId>, max: usize) -> Result<Part> {
        // Each source gives `max` entries at most. The part ends at the
        // smallest id that a source with more entries ends at.
        let mut found: BTreeMap<ObjId, Option<Loc>> = BTreeMap::new();
        let mut end: Option<ObjId> = None;
        let mut take = |recs: Vec<(ObjId, Option<Loc>)>| {
            if recs.len() == max {
                end = end.into_iter().chain(recs.last().map(|r| r.0)).min();
            }
            found.extend(recs);
        };
        for run in &self.runs {
            let recs = run.after(after, max)?;
            take(recs.iter().map(|r| entry_of(r)).collect());
        }
        let from = after.map_or(Bound::Unbounded, Bound::Excluded);
        let mem = self.mem.range((from, Bound::Unbounded)).take(max);
        take(mem.map(|(id, loc)| (*id, *loc)).collect());
        let part = found
            .into_iter()
            .filter(|(id, _)| end.is_none_or(|e| *id <= e))
            .filter_map(|(id, loc)| Some((id, loc?)))
            .collect();
        Ok((part, end))
    }

    /// At most `limit` ids above `after`, and if there are more.
    pub fn page(&self, after: Option<&ObjId>, limit: usize) -> Result<(Vec<ObjId>, bool)> {
        let mut out: Vec<ObjId> = Vec::new();
        let mut after = after.copied();
        loop {
            let (part, next) = self.part(after.as_ref(), STEP)?;
            out.extend(part.iter().map(|e| e.0));
            if out.len() > limit {
                out.truncate(limit);
                return Ok((out, true));
            }
            match next {
                None => return Ok((out, false)),
                next => after = next,
            }
        }
    }
}
