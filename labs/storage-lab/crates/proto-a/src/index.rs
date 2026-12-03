//! The index: where each object is.
//!
//! The entries of the pack that takes appends are in RAM. All others are in
//! sorted files ("runs"), newest first. The index is made from the Idx files
//! of the packs, so it can be lost. The manifest only makes an open faster.

use crate::files::{FileKey, FileStore, Ns, read_all};
use crate::sorted::{Cursor, ENTRY, ID, Loc, Merge, Sorted, Writer, parse};
use lab_facade::{ErrorKind, ObjId, Page, Result, StoreError};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::sync::{Arc, RwLock};

/// A sorted file, and the packs whose entries it has.
pub struct Run {
    pub file: Sorted,
    pub packs: Vec<u64>,
}

#[derive(Default)]
struct State {
    mem: BTreeMap<ObjId, Loc>,
    runs: Vec<Arc<Run>>,
    /// Goes up with each change of `runs`.
    changes: u64,
    /// Goes up when a GC takes entries away.
    swaps: u64,
}

pub struct Index {
    fs: Arc<dyn FileStore>,
    state: RwLock<State>,
}

const MANIFEST: FileKey = FileKey {
    ns: Ns::Manifest,
    num: 0,
};
const MAGIC: &[u8; 8] = b"SLAMANI1";
/// More runs than this start a merge.
const MAX_RUNS: usize = 8;
/// How often a lookup starts again when a file went away under it.
const TRIES: usize = 20;

impl Index {
    pub fn new(fs: Arc<dyn FileStore>) -> Self {
        Index {
            fs,
            state: RwLock::default(),
        }
    }

    /// The runs of the manifest. `None`: there is no good manifest, and the
    /// index is made from the Idx files.
    pub fn load(fs: &dyn FileStore) -> Result<Option<Vec<Arc<Run>>>> {
        for _ in 0..3 {
            let Some(d) = read_all(fs, MANIFEST)? else {
                return Ok(None);
            };
            let Some(list) = decode(&d) else { continue };
            let mut runs = Vec::new();
            for (key, count, packs) in list {
                match Sorted::open(fs, key, ENTRY) {
                    Ok(Some(file)) if file.count == count => {
                        runs.push(Arc::new(Run { file, packs }));
                    }
                    Err(e) if e.kind != ErrorKind::Corrupt => return Err(e),
                    _ => return Ok(None),
                }
            }
            return Ok(Some(runs));
        }
        Ok(None)
    }

    /// Writes the manifest. The packs of `dirty` are not in it, so an open
    /// reads their Idx files again.
    pub fn save(&self, dirty: &BTreeSet<u64>) -> Result<()> {
        self.fs.barrier(Ns::Run)?;
        let d = encode(&self.runs(), dirty);
        self.fs.put_durable(MANIFEST, &d, false)
    }

    /// Replaces all.
    pub fn set(&self, mem: BTreeMap<ObjId, Loc>, runs: Vec<Arc<Run>>) {
        let mut s = self.state.write().unwrap();
        s.mem = mem;
        s.runs = runs;
        s.changes += 1;
        s.swaps += 1;
    }

    pub fn runs(&self) -> Vec<Arc<Run>> {
        self.state.read().unwrap().runs.clone()
    }

    pub fn swaps(&self) -> u64 {
        self.state.read().unwrap().swaps
    }

    /// Every look before this is old for `pin`.
    pub fn swap(&self) {
        self.state.write().unwrap().swaps += 1;
    }

    /// Adds entries of the active pack.
    pub fn add(&self, new: impl Iterator<Item = (ObjId, Loc)>) {
        self.state.write().unwrap().mem.extend(new);
    }

    /// The active pack is sealed: its entries are in this run now.
    pub fn sealed(&self, pack: u64, run: Run) {
        let mut s = self.state.write().unwrap();
        s.mem.retain(|_, l| l.pack != pack);
        s.runs.insert(0, Arc::new(run));
        s.changes += 1;
    }

    /// Replaces the runs `old`, which are in a row, with `new`. `swap`: a GC
    /// takes entries away.
    pub fn replace(&self, old: &[Arc<Run>], new: Vec<Arc<Run>>, swap: bool) {
        let mut s = self.state.write().unwrap();
        let is_old = |r: &Arc<Run>| old.iter().any(|o| Arc::ptr_eq(o, r));
        let at = s.runs.iter().position(is_old).unwrap_or(s.runs.len());
        s.runs.retain(|r| !is_old(r));
        s.runs.splice(at..at, new);
        s.changes += 1;
        s.swaps += u64::from(swap);
    }

    /// Finds objects. The number is the count of the swaps before the look.
    pub fn find(&self, ids: &[ObjId], out: &mut Vec<Option<Loc>>) -> Result<u64> {
        let mut n = 0;
        loop {
            out.clear();
            let (runs, changes, swaps) = {
                let s = self.state.read().unwrap();
                out.extend(ids.iter().map(|id| s.mem.get(id).copied()));
                (s.runs.clone(), s.changes, s.swaps)
            };
            match self.find_in(&runs, ids, out) {
                Ok(()) => return Ok(swaps),
                Err(e) => self.look_again(e, changes, &mut n)?,
            }
        }
    }

    /// A file went away or changed under a reader: that is no error.
    fn look_again(&self, e: StoreError, changes: u64, n: &mut usize) -> Result<()> {
        *n += 1;
        let changed = self.state.read().unwrap().changes != changes;
        let gone = matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt);
        if gone && changed && *n < TRIES {
            return Ok(());
        }
        Err(e)
    }

    fn find_in(&self, runs: &[Arc<Run>], ids: &[ObjId], out: &mut [Option<Loc>]) -> Result<()> {
        for (id, loc) in ids.iter().zip(out) {
            for run in runs {
                if loc.is_some() {
                    break;
                }
                let e = run.file.get(&*self.fs, &id.0)?;
                *loc = e.map(|e| parse(&e).1);
            }
        }
        Ok(())
    }

    /// One page of ids in order. The token is the last id.
    pub fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        let mut n = 0;
        loop {
            let (mem, runs, changes) = {
                let s = self.state.read().unwrap();
                let from = match after.map(<[u8; ID]>::try_from) {
                    None => Bound::Unbounded,
                    Some(Ok(id)) => Bound::Excluded(ObjId(id)),
                    Some(Err(_)) => {
                        return Err(StoreError::new(ErrorKind::Unsupported, "scan"));
                    }
                };
                let mem = s.mem.range((from, Bound::Unbounded)).take(limit + 1);
                let mem: Vec<ObjId> = mem.map(|(id, _)| *id).collect();
                (mem, s.runs.clone(), s.changes)
            };
            match self.page(&mem, &runs, after, limit) {
                Ok(p) => return Ok(p),
                Err(e) => self.look_again(e, changes, &mut n)?,
            }
        }
    }

    fn page(
        &self,
        mem: &[ObjId],
        runs: &[Arc<Run>],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<ObjId>> {
        let limit = limit.max(1);
        let mut all = Merge::new(self.cursors(runs, after)?, ID);
        let mut mem = mem.iter().copied().peekable();
        let mut items: Vec<ObjId> = Vec::new();
        let mut next = None;
        loop {
            let of_run = all.peek().map(|e| parse(e).0);
            let id = match (mem.peek().copied(), of_run) {
                (None, None) => break,
                (Some(a), Some(b)) => a.min(b),
                (a, b) => a.or(b).expect("one of them is there"),
            };
            if mem.peek() == Some(&id) {
                mem.next();
            }
            if of_run == Some(id) {
                all.step()?;
            }
            let seen = items.last() == Some(&id) || after.is_some_and(|a| a == id.0);
            if seen {
                continue;
            }
            if items.len() == limit {
                next = items.last().map(|l| l.0.to_vec());
                break;
            }
            items.push(id);
        }
        Ok(Page { items, next })
    }

    fn cursors(&self, runs: &[Arc<Run>], from: Option<&[u8]>) -> Result<Vec<Cursor<'_>>> {
        let open = |r: &Arc<Run>| r.file.cursor(&*self.fs, from);
        runs.iter().map(open).collect()
    }

    /// All entries of some runs, newest first for one id.
    pub fn merged(&self, runs: &[Arc<Run>]) -> Result<Merge<'_>> {
        Ok(Merge::new(self.cursors(runs, None)?, ID))
    }

    /// Merges runs when there are too many. `num` is the number of the new
    /// one.
    pub fn maintain(&self, num: u64) -> Result<()> {
        let runs = self.runs();
        if runs.len() <= MAX_RUNS {
            return Ok(());
        }
        let mut n = 1;
        let mut total = runs[0].file.count;
        while n < runs.len() && (n < MAX_RUNS / 2 || runs[n].file.count <= total) {
            total += runs[n].file.count;
            n += 1;
        }
        let old = &runs[..n];
        let mut out = Writer::new(FileKey::new(Ns::Run, num), ENTRY);
        let mut all = self.merged(old)?;
        let mut last = [0; ID];
        while let Some(e) = all.peek() {
            if e[..ID] != last {
                last.copy_from_slice(&e[..ID]);
                out.push(&*self.fs, e)?;
            }
            all.step()?;
        }
        let file = out.finish(&*self.fs)?;
        let mut packs: Vec<u64> = old.iter().flat_map(|r| r.packs.clone()).collect();
        packs.sort_unstable();
        packs.dedup();
        self.replace(old, vec![Arc::new(Run { file, packs })], false);
        self.save(&BTreeSet::new())?;
        self.forget(old)
    }

    /// Removes the files of runs that are out of the index. An Idx file
    /// stays: it belongs to its pack.
    pub fn forget(&self, old: &[Arc<Run>]) -> Result<()> {
        let keys = old.iter().map(|r| r.file.key);
        let keys: Vec<FileKey> = keys.filter(|k| k.ns == Ns::Run).collect();
        self.fs.remove(&keys)
    }
}

/// Copies the records of a small sorted file.
pub fn all_of(fs: &dyn FileStore, file: &Sorted) -> Result<Vec<[u8; ENTRY]>> {
    let mut out = Vec::new();
    let mut c = file.cursor(fs, None)?;
    while let Some(e) = c.peek() {
        let mut a = [0; ENTRY];
        a.copy_from_slice(e);
        out.push(a);
        c.step()?;
    }
    Ok(out)
}

fn encode(runs: &[Arc<Run>], dirty: &BTreeSet<u64>) -> Vec<u8> {
    let mut d = MAGIC.to_vec();
    let mut long = |n: u64| d.extend_from_slice(&n.to_le_bytes());
    long(runs.len() as u64);
    for r in runs {
        long(u64::from(r.file.key.ns == Ns::Idx));
        long(r.file.key.num);
        long(r.file.count);
        let packs = r.packs.iter().copied().filter(|p| !dirty.contains(p));
        let packs: Vec<u64> = packs.collect();
        long(packs.len() as u64);
        packs.into_iter().for_each(&mut long);
    }
    let sum = blake3::hash(&d);
    d.extend_from_slice(sum.as_bytes());
    d
}

type Listed = (FileKey, u64, Vec<u64>);

fn decode(d: &[u8]) -> Option<Vec<Listed>> {
    let (d, sum) = d.split_at_checked(d.len().checked_sub(32)?)?;
    if blake3::hash(d).as_bytes() != sum {
        return None;
    }
    let mut rest = d.strip_prefix(MAGIC)?;
    let mut long = || {
        let (a, b) = rest.split_first_chunk::<8>()?;
        rest = b;
        Some(u64::from_le_bytes(*a))
    };
    let mut out = Vec::new();
    for _ in 0..long()? {
        let ns = if long()? == 1 { Ns::Idx } else { Ns::Run };
        let (num, count) = (long()?, long()?);
        let packs = (0..long()?).map(|_| long()).collect::<Option<_>>()?;
        out.push((FileKey::new(ns, num), count, packs));
    }
    Some(out)
}
