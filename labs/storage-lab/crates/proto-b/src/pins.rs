//! The objects that a put or a stream used and that no commit covers yet. No
//! GC takes them.
//!
//! A commit ends the pins of the calls that returned before it started. So the
//! pins are in rounds, and a commit starts a new round. A set goes when the
//! commit gave Ok and no call that was running at its start is as old as it.

use crate::contract::Scratch;
use crate::run::IdSet;
use lab_facade::{ObjId, Result};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The most sets. With more rounds, a round takes in the next one.
const SETS: usize = 8;

pub struct Pins {
    scratch: Arc<dyn Scratch>,
    cap: usize,
    round: u64,
    sets: Vec<(u64, IdSet)>,
    /// The calls that run, by the round that they started in.
    running: BTreeMap<u64, usize>,
}

impl Pins {
    /// `cap` is the number of ids in RAM, of all sets.
    pub fn new(scratch: &Arc<dyn Scratch>, cap: usize) -> Self {
        Pins {
            scratch: scratch.clone(),
            cap: cap.div_ceil(SETS),
            round: 0,
            sets: Vec::new(),
            running: BTreeMap::new(),
        }
    }

    /// A call starts. Give the number back to [`Pins::leave`].
    pub fn enter(&mut self) -> u64 {
        *self.running.entry(self.round).or_default() += 1;
        self.round
    }

    pub fn leave(&mut self, round: u64) {
        if let Some(n) = self.running.get_mut(&round) {
            *n -= 1;
            if *n == 0 {
                self.running.remove(&round);
            }
        }
    }

    pub fn add(&mut self, id: &ObjId) -> Result<()> {
        if self.sets.last().is_none_or(|s| s.0 != self.round) {
            let new = IdSet::new(&self.scratch, self.cap);
            self.sets.push((self.round, new));
        }
        match self.sets.last_mut() {
            Some((_, set)) => set.add(id),
            None => Ok(()),
        }
    }

    pub fn has(&self, id: &ObjId) -> Result<bool> {
        for (_, set) in &self.sets {
            if set.has(id)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Starts a new round. Gives the first round that is not complete.
    pub fn next_round(&mut self) -> u64 {
        let used = self.sets.last().is_some_and(|s| s.0 == self.round);
        if used && self.sets.len() < SETS {
            self.round += 1;
        }
        self.round
    }

    /// A GC starts. It keeps the sets below this round to its end.
    pub fn hold(&mut self) -> u64 {
        let round = self.next_round();
        let shared = self.sets.last().is_some_and(|s| s.0 == round);
        round + u64::from(shared)
    }

    /// A commit starts. Give the number to [`Pins::end_commit`].
    pub fn begin_commit(&mut self) -> u64 {
        let round = self.next_round();
        let oldest = self.running.keys().next().copied();
        oldest.unwrap_or(round).min(round)
    }

    /// The commit gave Ok. Gives the sets that it ends.
    pub fn end_commit(&mut self, cut: u64) -> Vec<(u64, IdSet)> {
        let n = self.sets.iter().take_while(|s| s.0 < cut).count();
        self.sets.drain(..n).collect()
    }
}
