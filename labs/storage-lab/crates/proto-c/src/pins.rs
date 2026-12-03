//! Pins: ids of objects that a GC must keep.
//!
//! - Many ids go to sorted scratch files, so the RAM is bounded.
//! - A layer has the pins of the puts between two commits. A commit with Ok
//!   ends the layers of the puts that had returned before it started.

use crate::index::{self, Run, Runs};
use crate::lower::Scratch;
use crate::pack::Loc;
use lab_facade::{ObjId, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The ids that stay in RAM.
const IN_RAM: usize = 16 << 10;

/// The runs are maps from id to place. A pin needs no place.
const NONE: Loc = Loc {
    pack: 0,
    off: 0,
    stored: 0,
    raw: 0,
    kind: 0,
};

/// A set of ids.
#[derive(Default, Clone)]
pub struct Pins {
    ram: BTreeMap<ObjId, Loc>,
    pub runs: Runs,
}

impl Pins {
    pub fn add(&mut self, ids: &[ObjId]) {
        self.ram.extend(ids.iter().map(|id| (*id, NONE)));
        if self.ram.len() >= IN_RAM {
            let full = std::mem::take(&mut self.ram);
            self.runs.push(Arc::new(Run::Mem(full)));
        }
    }

    /// Takes another set in.
    pub fn join(&mut self, other: &Pins) {
        self.runs.extend(other.runs.iter().cloned());
        let ids: Vec<ObjId> = other.ids();
        self.add(&ids);
    }

    /// The ids in RAM that are in no run.
    pub fn ids(&self) -> Vec<ObjId> {
        self.ram.keys().copied().collect()
    }

    /// The runs that must go to a file.
    pub fn full(&self) -> Option<Runs> {
        let mem = self.runs.iter().any(|r| matches!(&**r, Run::Mem(_)));
        mem.then(|| self.runs.clone())
    }

    /// Puts settled runs in the place of the ones that they were made of.
    pub fn settled(&mut self, old: &[Arc<Run>], new: Runs) {
        let same = self.runs.len() >= old.len()
            && self.runs.iter().zip(old).all(|(a, b)| Arc::ptr_eq(a, b));
        if same {
            self.runs.splice(0..old.len(), new);
        }
    }
}

pub fn settle(scratch: &Arc<dyn Scratch>, old: &Runs) -> Result<Runs> {
    let mut new = old.clone();
    index::settle(scratch, &mut new)?;
    Ok(new)
}

/// What puts stored and found, and no commit covers yet.
#[derive(Default)]
pub struct Layer {
    seq: u64,
    /// The ids of dedup hits.
    pub pins: Pins,
    /// The packs of new objects.
    pub packs: BTreeSet<u64>,
}

/// The layers, from the oldest to the newest. The newest one grows.
pub struct Layers {
    pub all: Vec<Layer>,
    next: u64,
    /// The streams that run.
    pub streams: usize,
}

/// More layers than this are put together.
const LAYERS: usize = 4;

impl Layers {
    pub fn new() -> Self {
        Layers {
            all: vec![Layer::default()],
            next: 1,
            streams: 0,
        }
    }

    pub fn newest(&mut self) -> &mut Layer {
        self.all.last_mut().expect("there is always one")
    }

    /// A commit starts. Gives what to end when it gave Ok. While a stream
    /// runs that is nothing.
    pub fn cut(&mut self) -> Option<u64> {
        if self.streams > 0 {
            return None;
        }
        let cut = self.newest().seq;
        self.all.push(Layer {
            seq: self.next,
            ..Layer::default()
        });
        self.next += 1;
        if self.all.len() > LAYERS {
            // Commits that failed. A newer commit ends both.
            let old = self.all.remove(0);
            self.all[0].pins.join(&old.pins);
            self.all[0].packs.extend(old.packs);
        }
        Some(cut)
    }

    /// A commit gave Ok.
    pub fn end(&mut self, cut: Option<u64>) {
        if let Some(cut) = cut {
            self.all.retain(|l| l.seq > cut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_ends_the_layers_before_it() {
        let id = |n: u8| ObjId::of(&[n]);
        let mut l = Layers::new();
        l.newest().pins.add(&[id(1)]);
        let first = l.cut();
        l.newest().pins.add(&[id(2)]);
        let second = l.cut();
        l.newest().pins.add(&[id(3)]);
        l.end(first);
        assert_eq!(l.all.len(), 2);
        l.streams = 1;
        assert_eq!(l.cut(), None);
        l.end(second);
        let left: Vec<ObjId> = l.all.iter().flat_map(|l| l.pins.ids()).collect();
        assert_eq!(left, [id(3)]);
        l.streams = 0;
        for n in 0..20 {
            l.newest().pins.add(&[id(n)]);
            l.cut();
        }
        assert!(l.all.len() <= LAYERS);
        assert_eq!(l.all[0].pins.ids().len(), 18);
    }

    #[test]
    fn many_pins_go_to_files() {
        use lab_facade::{CrashModel, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let s = crate::lower::scratch(&world, 1, false).unwrap();
        let mut p = Pins::default();
        let n = 3 * IN_RAM as u64 + 5;
        for i in 0..n {
            p.add(&[ObjId::of(&i.to_le_bytes())]);
            if let Some(old) = p.full() {
                let new = settle(&s, &old).unwrap();
                p.settled(&old, new);
            }
        }
        assert!(p.full().is_none());
        assert!(p.ids().len() < IN_RAM);
        let runs: u64 = p.runs.iter().map(|r| r.count()).sum();
        assert_eq!(runs + p.ids().len() as u64, n);
    }
}
