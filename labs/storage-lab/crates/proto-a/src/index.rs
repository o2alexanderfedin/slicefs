//! The index: where each object is.
//!
//! The entries of the pack that takes appends are in RAM. All others are in
//! sorted files ("runs"), newest first. The index is made from the Idx files
//! of the packs, so it can be lost. The manifest only makes an open faster.

use crate::files::{FileKey, FileStore, Ns, epoch_of, list_all, read_all};
use crate::sorted::{Cursor, ENTRY, ID, Loc, Merge, PLACE, Sorted, Writer, by_place, parse};
use lab_facade::{ErrorKind, ObjId, Page, Result, StoreError};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::sync::{Arc, RwLock};

/// A sorted file, and the packs whose entries it has.
pub struct Run {
    pub file: Sorted,
    pub packs: Vec<u64>,
    /// It can have entries that the Dead file has. Such an entry is not there.
    pub raw: bool,
}

#[derive(Default)]
struct State {
    mem: BTreeMap<ObjId, Loc>,
    runs: Vec<Arc<Run>>,
    /// The Dead file of the head that this index is for.
    dead: Option<Sorted>,
    /// Goes up with each change of `runs`.
    changes: u64,
    /// Goes up when a GC takes entries away.
    swaps: u64,
}

pub struct Index {
    fs: Arc<dyn FileStore>,
    state: RwLock<State>,
}

/// Each epoch has its own manifest, so a late write of an older session does
/// not touch the one of a newer one.
fn manifest(epoch: u64) -> FileKey {
    FileKey::new(Ns::Manifest, epoch << 32)
}

const MAGIC: &[u8; 8] = b"SLAMANI2";
/// More runs than this start a merge.
const MAX_RUNS: usize = 8;
/// One merge reads at most this many runs: each one needs a page of RAM.
const WIDE: usize = 64;
/// How often a lookup starts again when a file went away under it.
const TRIES: usize = 20;

impl Index {
    pub fn new(fs: Arc<dyn FileStore>) -> Self {
        Index {
            fs,
            state: RwLock::default(),
        }
    }

    /// The runs of the newest manifest of an epoch below `before`. `None`:
    /// there is no good one for this Dead file, and the index is made from
    /// the Idx files. With `claim` the runs get new names, so no older
    /// session can remove them.
    pub fn load(
        fs: &dyn FileStore,
        before: u64,
        dead: Option<u64>,
        claim: Option<&dyn Fn() -> u64>,
    ) -> Result<Option<Vec<Arc<Run>>>> {
        let nums = list_all(fs, Ns::Manifest)?;
        let Some(num) = nums.into_iter().rfind(|n| epoch_of(*n) < before) else {
            return Ok(None);
        };
        for _ in 0..3 {
            let Some(d) = read_all(fs, FileKey::new(Ns::Manifest, num))? else {
                return Ok(None);
            };
            let Some((of, list)) = decode(&d) else {
                continue;
            };
            if of != dead {
                // A GC came after it, maybe one of another host.
                return Ok(None);
            }
            let mut runs = Vec::new();
            for l in list {
                match Sorted::open(fs, l.key, ENTRY) {
                    Ok(Some(file)) if file.count == l.count => {
                        let (packs, raw) = (l.packs, l.raw);
                        runs.push(Run { file, packs, raw });
                    }
                    Err(e) if e.kind != ErrorKind::Corrupt => return Err(e),
                    _ => return Ok(None),
                }
            }
            if let Some(number) = claim {
                for r in runs.iter_mut().filter(|r| r.file.key.ns == Ns::Run) {
                    let to = FileKey::new(Ns::Run, number());
                    if !fs.rename(r.file.key, to)? {
                        return Ok(None);
                    }
                    r.file.key = to;
                }
            }
            return Ok(Some(runs.into_iter().map(Arc::new).collect()));
        }
        Ok(None)
    }

    /// Writes the manifest, with only the packs that exist. No GC may be
    /// between its swap and its publish.
    pub fn save(&self, epoch: u64, known: &BTreeSet<u64>) -> Result<()> {
        self.fs.barrier(Ns::Run)?;
        let (runs, dead) = {
            let s = self.state.read().unwrap();
            (s.runs.clone(), s.dead.map(|d| d.key.num))
        };
        let d = encode(&runs, dead, known);
        self.fs.put_durable(manifest(epoch), &d)
    }

    /// Replaces all.
    pub fn set(&self, mem: BTreeMap<ObjId, Loc>, runs: Vec<Arc<Run>>, dead: Option<Sorted>) {
        let mut s = self.state.write().unwrap();
        s.mem = mem;
        s.runs = runs;
        s.dead = dead;
        s.changes += 1;
        s.swaps += 1;
    }

    pub fn dead(&self) -> Option<Sorted> {
        self.state.read().unwrap().dead
    }

    /// The head names another Dead file now.
    pub fn set_dead(&self, dead: Option<Sorted>) {
        let mut s = self.state.write().unwrap();
        s.dead = dead;
        s.changes += 1;
    }

    /// Adds runs that are older than all others.
    pub fn adopt(&self, runs: Vec<Arc<Run>>) {
        if runs.is_empty() {
            return;
        }
        let mut s = self.state.write().unwrap();
        s.runs.extend(runs);
        s.changes += 1;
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
            let (runs, dead, changes, swaps) = {
                let s = self.state.read().unwrap();
                out.extend(ids.iter().map(|id| s.mem.get(id).copied()));
                (s.runs.clone(), s.dead, s.changes, s.swaps)
            };
            match self.find_in(&runs, dead.as_ref(), ids, out) {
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

    /// True when an entry of a run is not there any more.
    pub fn gone(&self, raw: bool, dead: Option<&Sorted>, e: &[u8]) -> Result<bool> {
        match dead.filter(|_| raw) {
            None => Ok(false),
            Some(d) => Ok(d.get(&*self.fs, &by_place(e)[..PLACE])?.is_some()),
        }
    }

    fn find_in(
        &self,
        runs: &[Arc<Run>],
        dead: Option<&Sorted>,
        ids: &[ObjId],
        out: &mut [Option<Loc>],
    ) -> Result<()> {
        for (id, loc) in ids.iter().zip(out) {
            for run in runs {
                if loc.is_some() {
                    break;
                }
                if let Some(e) = run.file.get(&*self.fs, &id.0)?
                    && !self.gone(run.raw, dead, &e)?
                {
                    *loc = Some(parse(&e).1);
                }
            }
        }
        Ok(())
    }

    /// One page of ids in order. The token is the last id.
    pub fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        let mut n = 0;
        loop {
            let (mem, runs, dead, changes) = {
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
                (mem, s.runs.clone(), s.dead, s.changes)
            };
            match self.page(&mem, &runs, dead.as_ref(), after, limit) {
                Ok(p) => return Ok(p),
                Err(e) => self.look_again(e, changes, &mut n)?,
            }
        }
    }

    fn page(
        &self,
        mem: &[ObjId],
        runs: &[Arc<Run>],
        dead: Option<&Sorted>,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<ObjId>> {
        let limit = limit.max(1);
        let raw = runs.iter().any(|r| r.raw);
        let mut all = Merge::new(self.cursors(runs, after)?, ID);
        let mut mem = mem.iter().copied().peekable();
        let mut items: Vec<ObjId> = Vec::new();
        let mut next = None;
        loop {
            let of_run = all.peek().map(|e| parse(e).0);
            if let Some(e) = all.peek()
                && self.gone(raw, dead, e)?
            {
                all.step()?;
                continue;
            }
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
    pub fn maintain(
        &self,
        number: &dyn Fn() -> u64,
        epoch: u64,
        known: &BTreeSet<u64>,
    ) -> Result<()> {
        let mut old = Vec::new();
        // Many runs, as after a lost manifest: one round over all of them
        // after the other.
        while self.runs().len() > WIDE {
            for part in self.runs().chunks(WIDE) {
                self.join(part, number())?;
                old.extend_from_slice(part);
            }
        }
        let runs = self.runs();
        if runs.len() > MAX_RUNS {
            let mut n = 1;
            let mut total = runs[0].file.count;
            while n < runs.len() && (n < MAX_RUNS / 2 || runs[n].file.count <= total) {
                total += runs[n].file.count;
                n += 1;
            }
            self.join(&runs[..n], number())?;
            old.extend_from_slice(&runs[..n]);
        }
        if old.is_empty() {
            return Ok(());
        }
        self.save(epoch, known)?;
        self.forget(&old)
    }

    /// Makes own runs of the ones that can have dead entries. An older session
    /// whose GC is in the head can still remove the Idx files of these.
    pub fn own_runs(&self, number: &dyn Fn() -> u64) -> Result<()> {
        loop {
            let runs = self.runs();
            let raw = runs.iter().skip_while(|r| !r.raw).take_while(|r| r.raw);
            let part: Vec<Arc<Run>> = raw.take(WIDE).cloned().collect();
            if part.is_empty() {
                return Ok(());
            }
            self.join(&part, number())?;
        }
    }

    /// Makes one run of some that are in a row.
    fn join(&self, old: &[Arc<Run>], num: u64) -> Result<()> {
        let mut out = Writer::new(FileKey::new(Ns::Run, num), ENTRY);
        let dead = self.dead();
        let raw = old.iter().any(|r| r.raw);
        let mut all = self.merged(old)?;
        let mut last = [0; ID];
        while let Some(e) = all.peek() {
            if e[..ID] != last && !self.gone(raw, dead.as_ref(), e)? {
                last.copy_from_slice(&e[..ID]);
                out.push(&*self.fs, e)?;
            }
            all.step()?;
        }
        let file = out.finish(&*self.fs)?;
        let mut packs: Vec<u64> = old.iter().flat_map(|r| r.packs.clone()).collect();
        packs.sort_unstable();
        packs.dedup();
        let raw = false;
        let new = match file.count {
            0 => Vec::new(),
            _ => vec![Arc::new(Run { file, packs, raw })],
        };
        self.replace(old, new, false);
        Ok(())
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

fn encode(runs: &[Arc<Run>], dead: Option<u64>, known: &BTreeSet<u64>) -> Vec<u8> {
    let mut d = MAGIC.to_vec();
    let mut long = |n: u64| d.extend_from_slice(&n.to_le_bytes());
    long(dead.map_or(0, |n| n + 1));
    long(runs.len() as u64);
    for r in runs {
        long(u64::from(r.file.key.ns == Ns::Idx) + 2 * u64::from(r.raw));
        long(r.file.key.num);
        long(r.file.count);
        let packs = r.packs.iter().copied().filter(|p| known.contains(p));
        let packs: Vec<u64> = packs.collect();
        long(packs.len() as u64);
        packs.into_iter().for_each(&mut long);
    }
    let sum = blake3::hash(&d);
    d.extend_from_slice(sum.as_bytes());
    d
}

struct Listed {
    key: FileKey,
    count: u64,
    packs: Vec<u64>,
    raw: bool,
}

/// The Dead file and the runs.
fn decode(d: &[u8]) -> Option<(Option<u64>, Vec<Listed>)> {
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
    let dead = long()?.checked_sub(1);
    for _ in 0..long()? {
        let kind = long()?;
        let ns = if kind & 1 == 1 { Ns::Idx } else { Ns::Run };
        let (num, count) = (long()?, long()?);
        let packs = (0..long()?).map(|_| long()).collect::<Option<_>>()?;
        out.push(Listed {
            key: FileKey::new(ns, num),
            count,
            packs,
            raw: kind & 2 != 0,
        });
    }
    Some((dead, out))
}
