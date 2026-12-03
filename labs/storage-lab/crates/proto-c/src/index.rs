//! The index: id to place. New entries are in a map in RAM; a full map
//! becomes a sorted run in a scratch file. The index is made again from the
//! pack tables at each open, so nothing of it must survive.
//!
//! RAM for a run in a file: 10 bits per id (a bloom filter) and one id per
//! block of [`BLOCK`] entries.

use crate::lower::Scratch;
use crate::pack::{ID, Loc, corrupt, id_at, short_hash, u32_at, u64_at};
use lab_facade::{ErrorKind, ObjId, Result};
use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const ENTRY: usize = ID + 21;
/// The entries of a block.
const BLOCK: usize = 64;
const HASH: usize = 16;
const FULL: usize = BLOCK * ENTRY + HASH;
/// The bytes of one write of a run.
const WRITE: usize = 256 << 10;
const BITS: u64 = 10;
const PROBES: usize = 7;

/// Makes scratch names that no other session of this process takes.
static NAMES: AtomicU64 = AtomicU64::new(0);

/// Makes a new scratch file.
pub fn new_file(scratch: &dyn Scratch, kind: &str) -> Result<String> {
    loop {
        let n = NAMES.fetch_add(1, Ordering::Relaxed);
        let name = format!("{kind}-{n:08x}");
        match scratch.create(&name) {
            // Another process has it.
            Err(e) if e.kind == ErrorKind::AlreadyExists => {}
            r => return r.map(|()| name),
        }
    }
}

struct Bloom(Vec<u64>);

impl Bloom {
    fn new(ids: u64) -> Self {
        Bloom(vec![0; (ids * BITS).div_ceil(64).max(1) as usize])
    }

    /// The bits of an id. An id is a hash, so its own bytes are random.
    fn bits(&self, id: &ObjId) -> impl Iterator<Item = (usize, u64)> + use<> {
        let n = self.0.len() as u64 * 64;
        let (a, b) = (u64_at(&id.0, 1), u64_at(&id.0, 9) | 1);
        (0..PROBES as u64).map(move |i| {
            let bit = a.wrapping_add(b.wrapping_mul(i)) % n;
            ((bit / 64) as usize, 1 << (bit % 64))
        })
    }

    fn add(&mut self, id: &ObjId) {
        for (w, bit) in self.bits(id) {
            self.0[w] |= bit;
        }
    }

    fn may_have(&self, id: &ObjId) -> bool {
        self.bits(id).all(|(w, bit)| self.0[w] & bit != 0)
    }
}

/// A sorted run in a scratch file, which is removed with it.
pub struct FileRun {
    scratch: Arc<dyn Scratch>,
    name: String,
    count: u64,
    /// The first id of each block.
    first: Vec<ObjId>,
    bloom: Bloom,
}

impl Drop for FileRun {
    fn drop(&mut self) {
        // The next open as Writer removes what stays.
        let _ = self.scratch.remove(&self.name);
    }
}

impl FileRun {
    fn block(&self, b: usize) -> Result<Vec<(ObjId, Loc)>> {
        let n = (self.count - (b * BLOCK) as u64).min(BLOCK as u64) as usize;
        let mut buf = vec![0; n * ENTRY + HASH];
        self.scratch.read(&self.name, (b * FULL) as u64, &mut buf)?;
        let (data, hash) = buf.split_at(n * ENTRY);
        if short_hash(data) != *hash {
            return Err(corrupt("index.block"));
        }
        Ok(data
            .as_chunks::<ENTRY>()
            .0
            .iter()
            .map(|e| {
                let loc = Loc {
                    pack: u64_at(e, ID),
                    off: u32_at(e, ID + 8),
                    stored: u32_at(e, ID + 12),
                    raw: u32_at(e, ID + 16),
                    kind: e[ID + 20],
                };
                (id_at(e, 0), loc)
            })
            .collect())
    }

    /// The block that can have the id.
    fn block_of(&self, id: &ObjId) -> Option<usize> {
        if !self.bloom.may_have(id) {
            return None;
        }
        self.first.partition_point(|f| f <= id).checked_sub(1)
    }
}

/// Sorted entries that do not change.
pub enum Run {
    Mem(BTreeMap<ObjId, Loc>),
    File(FileRun),
}

pub type Runs = Vec<Arc<Run>>;

impl Run {
    pub fn count(&self) -> u64 {
        match self {
            Run::Mem(m) => m.len() as u64,
            Run::File(f) => f.count,
        }
    }

    pub fn find(&self, id: &ObjId) -> Result<Option<Loc>> {
        match self {
            Run::Mem(m) => Ok(m.get(id).copied()),
            Run::File(f) => {
                let Some(b) = f.block_of(id) else {
                    return Ok(None);
                };
                let block = f.block(b)?;
                let at = block.binary_search_by(|(i, _)| i.cmp(id));
                Ok(at.ok().map(|i| block[i].1))
            }
        }
    }

    /// Adds ids that a search for `id` has to look at.
    pub fn near(&self, id: &ObjId, out: &mut Vec<ObjId>) -> Result<()> {
        match self {
            Run::Mem(m) => {
                if m.contains_key(id) {
                    out.push(*id);
                }
            }
            Run::File(f) => {
                if let Some(b) = f.block_of(id) {
                    out.extend(f.block(b)?.iter().map(|(i, _)| *i));
                }
            }
        }
        Ok(())
    }
}

/// Looks in the newest run first.
pub fn find(runs: &[Arc<Run>], id: &ObjId) -> Result<Option<Loc>> {
    for r in runs.iter().rev() {
        if let Some(l) = r.find(id)? {
            return Ok(Some(l));
        }
    }
    Ok(None)
}

/// Walks one run. It holds one block.
struct Cursor {
    run: Arc<Run>,
    /// For a map: give ids after this one.
    after: Option<ObjId>,
    block: std::vec::IntoIter<(ObjId, Loc)>,
    next_block: usize,
    now: Option<(ObjId, Loc)>,
}

impl Cursor {
    fn new(run: &Arc<Run>, after: Option<ObjId>) -> Result<Self> {
        let next_block = match (&**run, &after) {
            (Run::File(f), Some(id)) => {
                let b = f.first.partition_point(|x| x <= id);
                b.saturating_sub(1)
            }
            _ => 0,
        };
        let mut c = Cursor {
            run: run.clone(),
            after,
            block: Vec::new().into_iter(),
            next_block,
            now: None,
        };
        c.step()?;
        while c.now.is_some_and(|(id, _)| after.is_some_and(|a| id <= a)) {
            c.step()?;
        }
        Ok(c)
    }

    fn step(&mut self) -> Result<()> {
        match &*self.run {
            Run::Mem(m) => {
                let from = self.after.map_or(Bound::Unbounded, Bound::Excluded);
                let next = m.range((from, Bound::Unbounded)).next();
                self.now = next.map(|(id, l)| (*id, *l));
                self.after = self.now.map(|(id, _)| id).or(self.after);
            }
            Run::File(f) => {
                self.now = self.block.next();
                if self.now.is_none() && self.next_block < f.first.len() {
                    self.block = f.block(self.next_block)?.into_iter();
                    self.next_block += 1;
                    self.now = self.block.next();
                }
            }
        }
        Ok(())
    }
}

/// Walks many runs in the order of the ids. Of two entries with one id the
/// one of the newer run comes, once.
pub struct Merge {
    /// From the oldest to the newest.
    cursors: Vec<Cursor>,
}

impl Merge {
    pub fn new(runs: &[Arc<Run>], after: Option<ObjId>) -> Result<Self> {
        let cursors = runs.iter().map(|r| Cursor::new(r, after));
        Ok(Merge {
            cursors: cursors.collect::<Result<_>>()?,
        })
    }

    pub fn next(&mut self) -> Result<Option<(ObjId, Loc)>> {
        let Some(least) = self.cursors.iter().filter_map(|c| c.now).map(|e| e.0).min() else {
            return Ok(None);
        };
        let mut found = None;
        for c in &mut self.cursors {
            if let Some((id, l)) = c.now
                && id == least
            {
                found = Some((id, l));
                c.step()?;
            }
        }
        Ok(found)
    }
}

/// Makes a run of entries that come in order. A small run stays in RAM.
pub struct Builder {
    scratch: Arc<dyn Scratch>,
    /// The most entries that stay in RAM.
    in_ram: usize,
    ram: BTreeMap<ObjId, Loc>,
    file: Option<FileRun>,
    /// Bytes that are not written yet.
    buf: Vec<u8>,
    written: u64,
    block_at: usize,
    /// How many entries can come at the most.
    most: u64,
}

impl Builder {
    pub fn new(scratch: &Arc<dyn Scratch>, in_ram: usize, most: u64) -> Self {
        Builder {
            scratch: scratch.clone(),
            in_ram,
            ram: BTreeMap::new(),
            file: None,
            buf: Vec::new(),
            written: 0,
            block_at: 0,
            most,
        }
    }

    pub fn add(&mut self, id: ObjId, loc: Loc) -> Result<()> {
        if self.file.is_none() {
            self.ram.insert(id, loc);
            if self.ram.len() <= self.in_ram {
                return Ok(());
            }
            self.file = Some(FileRun {
                scratch: self.scratch.clone(),
                name: new_file(&*self.scratch, "run")?,
                count: 0,
                first: Vec::new(),
                bloom: Bloom::new(self.most),
            });
            for (id, loc) in std::mem::take(&mut self.ram) {
                self.write_entry(id, loc)?;
            }
            return Ok(());
        }
        self.write_entry(id, loc)
    }

    fn write_entry(&mut self, id: ObjId, l: Loc) -> Result<()> {
        let Some(f) = &mut self.file else {
            return Ok(());
        };
        if f.count.is_multiple_of(BLOCK as u64) {
            f.first.push(id);
            self.block_at = self.buf.len();
        }
        f.count += 1;
        f.bloom.add(&id);
        self.buf.extend_from_slice(&id.0);
        self.buf.extend_from_slice(&l.pack.to_le_bytes());
        for n in [l.off, l.stored, l.raw] {
            self.buf.extend_from_slice(&n.to_le_bytes());
        }
        self.buf.push(l.kind);
        if f.count.is_multiple_of(BLOCK as u64) {
            self.end_block();
            if self.buf.len() >= WRITE {
                self.write()?;
            }
        }
        Ok(())
    }

    fn end_block(&mut self) {
        let hash = short_hash(&self.buf[self.block_at..]);
        self.buf.extend_from_slice(&hash);
    }

    fn write(&mut self) -> Result<()> {
        if let Some(f) = &self.file {
            self.scratch.write(&f.name, self.written, &self.buf)?;
        }
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    pub fn finish(mut self) -> Result<Run> {
        if let Some(f) = &self.file {
            if !f.count.is_multiple_of(BLOCK as u64) {
                self.end_block();
            }
            if !self.buf.is_empty() {
                self.write()?;
            }
        }
        Ok(match self.file {
            Some(f) => Run::File(f),
            None => Run::Mem(self.ram),
        })
    }
}

/// Moves maps to files and puts small files together.
pub fn settle(scratch: &Arc<dyn Scratch>, runs: &mut Runs) -> Result<()> {
    while let Some(at) = unsettled(runs) {
        let new = Arc::new(merged(scratch, &runs[at.clone()])?);
        runs.splice(at, [new]);
    }
    Ok(())
}

/// The runs that become one run next.
pub fn unsettled(runs: &[Arc<Run>]) -> Option<std::ops::Range<usize>> {
    if let Some(i) = runs.iter().position(|r| matches!(&**r, Run::Mem(_))) {
        return Some(i..i + 1);
    }
    // The sizes of the files at least halve from one to the next.
    let pair = (1..runs.len()).find(|i| runs[i - 1].count() < 2 * runs[*i].count());
    pair.map(|i| i - 1..i + 1)
}

/// Puts runs together. The newer ones are later in the list.
pub fn merged(scratch: &Arc<dyn Scratch>, runs: &[Arc<Run>]) -> Result<Run> {
    let most = runs.iter().map(|r| r.count()).sum();
    let mut b = Builder::new(scratch, 0, most);
    let mut m = Merge::new(runs, None)?;
    while let Some((id, l)) = m.next()? {
        b.add(id, l)?;
    }
    b.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lab_facade::{CrashModel, World, WorldSpec};
    use lab_world::FaultWorld;

    fn scratch() -> (Arc<dyn World>, Arc<dyn Scratch>) {
        let spec = WorldSpec {
            model: CrashModel::DirtyWindow,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = FaultWorld::new(spec, None, None);
        let s = crate::lower::scratch(&world, 1, false).unwrap();
        (world, s)
    }

    fn entry(n: u64, pack: u64) -> (ObjId, Loc) {
        let loc = Loc {
            pack,
            off: n as u32,
            stored: 1,
            raw: 2,
            kind: 0,
        };
        (ObjId::of(&n.to_le_bytes()), loc)
    }

    /// Runs with the same ids in part; the newer run wins in each way to
    /// look.
    #[test]
    fn runs_in_ram_and_in_files_agree() {
        let (world, s) = scratch();
        let mut want = BTreeMap::new();
        let mut runs: Runs = Vec::new();
        for (pack, range) in [(1, 0..500u64), (2, 300..431), (3, 900..901)] {
            let map: BTreeMap<_, _> = range.map(|n| entry(n, pack)).collect();
            want.extend(map.clone());
            let run = Arc::new(Run::Mem(map));
            runs.push(match pack {
                2 => run,
                _ => Arc::new(merged(&s, &[run]).unwrap()),
            });
        }
        assert!(matches!(&*runs[0], Run::File(_)));
        for runs in [runs.clone(), vec![Arc::new(merged(&s, &runs).unwrap())]] {
            for n in 0..1000 {
                let (id, _) = entry(n, 0);
                assert_eq!(find(&runs, &id).unwrap(), want.get(&id).copied());
            }
            let mut m = Merge::new(&runs, None).unwrap();
            let mut got = Vec::new();
            while let Some(e) = m.next().unwrap() {
                got.push(e);
            }
            let all: Vec<_> = want.iter().map(|(a, b)| (*a, *b)).collect();
            assert_eq!(got, all);
            for at in [0, 63, 64, 65, 200, all.len() - 1] {
                let mut m = Merge::new(&runs, Some(all[at].0)).unwrap();
                assert_eq!(m.next().unwrap(), all.get(at + 1).copied());
            }
        }
        drop(runs);
        let names = world.faults().unwrap().names(lab_facade::Space::Local);
        assert_eq!(names, Vec::<String>::new());
    }
}
