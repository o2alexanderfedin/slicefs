//! Sorted runs of records of one width in scratch files. The first 33 bytes of
//! a record are its id. Ids are hashes, so a lookup guesses the page from the
//! id and needs no table in RAM.

use crate::contract::Scratch;
use lab_facade::{ErrorKind, ObjId, Result, StoreError};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

const ID: usize = 33;
/// The records of one page.
const PER_PAGE: usize = 64;
/// The hash at the end of a page.
const SUM: usize = 16;
/// The bytes of one write.
const WRITE: usize = 64 << 10;
/// The steps of a lookup that go to the next page. After them it halves.
const NEAR: u32 = 4;

/// A run.
pub struct Run {
    scratch: Arc<dyn Scratch>,
    file: u64,
    width: usize,
    count: u64,
    /// The number and the bytes of the last page that was read.
    last: Mutex<Option<(u64, Arc<Vec<u8>>)>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.scratch.remove(self.file);
    }
}

/// Writes a run. The ids must go up.
pub struct RunWriter {
    run: Run,
    page: Vec<u8>,
    buf: Vec<u8>,
    written: u64,
}

impl RunWriter {
    pub fn new(scratch: &Arc<dyn Scratch>, width: usize) -> Result<Self> {
        let file = scratch.create()?;
        Ok(RunWriter {
            run: Run {
                scratch: scratch.clone(),
                file,
                width,
                count: 0,
                last: Mutex::default(),
            },
            page: Vec::new(),
            buf: Vec::new(),
            written: 0,
        })
    }

    /// Adds a record. After an error the same record can be added again.
    pub fn push(&mut self, rec: &[u8]) -> Result<()> {
        if self.buf.len() >= WRITE {
            self.flush()?;
        }
        self.page.extend_from_slice(rec);
        self.run.count += 1;
        if self.page.len() == PER_PAGE * self.run.width {
            self.end_page();
        }
        Ok(())
    }

    /// Every page has the same size.
    fn end_page(&mut self) {
        self.page.resize(PER_PAGE * self.run.width, 0);
        let sum = blake3::hash(&self.page);
        self.buf.append(&mut self.page);
        self.buf.extend_from_slice(&sum.as_bytes()[..SUM]);
    }

    fn flush(&mut self) -> Result<()> {
        let run = &self.run;
        run.scratch.write(run.file, self.written, &self.buf)?;
        self.written += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    /// Ends the run. After an error it can be called again.
    pub fn finish(&mut self) -> Result<()> {
        if !self.page.is_empty() {
            self.end_page();
        }
        if !self.buf.is_empty() {
            self.flush()?;
        }
        Ok(())
    }

    /// The run, after `finish`.
    pub fn done(self) -> Run {
        self.run
    }
}

impl Run {
    fn page(&self, n: u64) -> Result<Arc<Vec<u8>>> {
        let mut last = self.last.lock().unwrap();
        if let Some((at, page)) = &*last
            && *at == n
        {
            return Ok(page.clone());
        }
        let bytes = PER_PAGE * self.width;
        let mut buf = vec![0; bytes + SUM];
        self.scratch
            .read(self.file, n * (bytes + SUM) as u64, &mut buf)?;
        if blake3::hash(&buf[..bytes]).as_bytes()[..SUM] != buf[bytes..] {
            return Err(StoreError::new(ErrorKind::Corrupt, "scratch page"));
        }
        let left = self.count - n * PER_PAGE as u64;
        buf.truncate(self.width * left.min(PER_PAGE as u64) as usize);
        let page = Arc::new(buf);
        *last = Some((n, page.clone()));
        Ok(page)
    }

    fn pages(&self) -> u64 {
        self.count.div_ceil(PER_PAGE as u64)
    }

    /// The first page whose last id is not below `id`.
    fn seek(&self, id: &[u8]) -> Result<u64> {
        let (mut lo, mut hi) = (0, self.pages());
        // The guess: the ids are spread evenly.
        let key = u64::from_be_bytes(std::array::from_fn(|i| id[1 + i]));
        let mut at = ((u128::from(key) * u128::from(hi)) >> 64) as u64;
        let mut steps = 0;
        while lo < hi {
            at = at.clamp(lo, hi - 1);
            let page = self.page(at)?;
            if &page[page.len() - self.width..][..ID] < id {
                lo = at + 1;
                at = lo;
            } else {
                hi = at;
                at = at.saturating_sub(1);
            }
            steps += 1;
            if steps > NEAR {
                at = lo + (hi - lo) / 2;
            }
        }
        Ok(lo)
    }

    /// The record of an id.
    pub fn get(&self, id: &ObjId) -> Result<Option<Vec<u8>>> {
        let n = self.seek(&id.0)?;
        if n >= self.pages() {
            return Ok(None);
        }
        let page = self.page(n)?;
        let rec = page.chunks_exact(self.width).find(|r| r[..ID] == id.0);
        Ok(rec.map(<[u8]>::to_vec))
    }

    /// At most `max` records, from the first id above `after` on.
    pub fn after(&self, after: Option<&ObjId>, max: usize) -> Result<Vec<Vec<u8>>> {
        let mut n = match after {
            None => 0,
            Some(id) => self.seek(&id.0)?,
        };
        let mut out = Vec::new();
        while out.len() < max && n < self.pages() {
            let page = self.page(n)?;
            let recs = page.chunks_exact(self.width);
            let new = recs.filter(|r| after.is_none_or(|a| r[..ID] > a.0[..]));
            out.extend(new.take(max - out.len()).map(<[u8]>::to_vec));
            n += 1;
        }
        Ok(out)
    }
}

/// The ids of two runs of ids.
fn join(scratch: &Arc<dyn Scratch>, a: &Run, b: &Run) -> Result<Run> {
    const STEP: usize = 256;
    let mut w = RunWriter::new(scratch, ID)?;
    let mut after: Option<ObjId> = None;
    loop {
        let x = a.after(after.as_ref(), STEP)?;
        let y = b.after(after.as_ref(), STEP)?;
        // Up to the first end of a part that has more.
        let full = [&x, &y].into_iter().filter(|p| p.len() == STEP);
        let end = full.filter_map(|p| p.last().cloned()).min();
        let mut all: BTreeSet<Vec<u8>> = x.into_iter().chain(y).collect();
        if let Some(end) = &end {
            all.retain(|r| r <= end);
        }
        for rec in &all {
            w.push(rec)?;
        }
        match end {
            Some(end) => after = end[..].try_into().ok().map(ObjId),
            None => break,
        }
    }
    w.finish()?;
    Ok(w.done())
}

/// A set of ids that spills to runs.
pub struct IdSet {
    scratch: Arc<dyn Scratch>,
    cap: usize,
    mem: BTreeSet<ObjId>,
    runs: Vec<Run>,
}

impl IdSet {
    pub fn new(scratch: &Arc<dyn Scratch>, cap: usize) -> Self {
        IdSet {
            scratch: scratch.clone(),
            cap,
            mem: BTreeSet::new(),
            runs: Vec::new(),
        }
    }

    pub fn add(&mut self, id: &ObjId) -> Result<()> {
        if self.mem.len() >= self.cap {
            let mut w = RunWriter::new(&self.scratch, ID)?;
            for id in &self.mem {
                w.push(&id.0)?;
            }
            w.finish()?;
            self.runs.push(w.done());
            self.mem.clear();
        }
        // Each run is more than twice as long as the next one, so there are
        // few. After an error the runs stay, and the next add tries again.
        while let [.., a, b] = &self.runs[..]
            && a.count <= 2 * b.count
        {
            let both = join(&self.scratch, a, b)?;
            self.runs.truncate(self.runs.len() - 2);
            self.runs.push(both);
        }
        self.mem.insert(*id);
        Ok(())
    }

    pub fn has(&self, id: &ObjId) -> Result<bool> {
        if self.mem.contains(id) {
            return Ok(true);
        }
        for r in &self.runs {
            if r.get(id)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Mem(Mutex<(u64, HashMap<u64, Vec<u8>>)>);

    impl Scratch for Mem {
        fn create(&self) -> Result<u64> {
            let mut m = self.0.lock().unwrap();
            m.0 += 1;
            let n = m.0;
            m.1.insert(n, Vec::new());
            Ok(n)
        }
        fn write(&self, file: u64, off: u64, data: &[u8]) -> Result<()> {
            let mut m = self.0.lock().unwrap();
            let f = m.1.get_mut(&file).unwrap();
            f.resize(off as usize, 0);
            f.extend_from_slice(data);
            Ok(())
        }
        fn read(&self, file: u64, off: u64, buf: &mut [u8]) -> Result<()> {
            let m = self.0.lock().unwrap();
            let off = off as usize;
            buf.copy_from_slice(&m.1[&file][off..off + buf.len()]);
            Ok(())
        }
        fn remove(&self, file: u64) {
            self.0.lock().unwrap().1.remove(&file);
        }
        fn start(&self, _: lab_facade::Epoch) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_run_finds_each_id_and_no_other() {
        let mem = Arc::new(Mem::default());
        let scratch: Arc<dyn Scratch> = mem.clone();
        for n in [0u32, 1, 63, 64, 65, 1000, 5000] {
            let mut ids: Vec<ObjId> = (0..n).map(|i| ObjId::of(&i.to_le_bytes())).collect();
            // Some ids that are not spread evenly.
            for i in 0..n.min(700) {
                let mut id = [0; 33];
                id[0] = ObjId::TAG;
                id[29..].copy_from_slice(&i.to_be_bytes());
                ids.push(ObjId(id));
            }
            ids.sort();
            let mut w = RunWriter::new(&scratch, ID).unwrap();
            for id in &ids {
                w.push(&id.0).unwrap();
            }
            w.finish().unwrap();
            let run = w.done();
            for id in &ids {
                assert!(run.get(id).unwrap().is_some(), "{n}");
            }
            for i in 0..100u32 {
                let id = ObjId::of(&(1_000_000 + i).to_le_bytes());
                assert!(run.get(&id).unwrap().is_none());
            }
            let mut got: Vec<Vec<u8>> = Vec::new();
            loop {
                let last = got.last().map(|r| ObjId(r[..].try_into().unwrap()));
                let more = run.after(last.as_ref(), 7).unwrap();
                if more.is_empty() {
                    break;
                }
                got.extend(more);
            }
            let want: Vec<Vec<u8>> = ids.iter().map(|id| id.0.to_vec()).collect();
            assert_eq!(got, want);
        }
        assert!(mem.0.lock().unwrap().1.is_empty(), "dropped runs go");
    }

    #[test]
    fn a_wrong_byte_of_a_page_is_found() {
        let mem = Arc::new(Mem::default());
        let scratch: Arc<dyn Scratch> = mem.clone();
        let mut w = RunWriter::new(&scratch, ID).unwrap();
        let mut ids: Vec<ObjId> = (0..100u32).map(|i| ObjId::of(&i.to_le_bytes())).collect();
        ids.sort();
        for id in &ids {
            w.push(&id.0).unwrap();
        }
        w.finish().unwrap();
        let run = w.done();
        let file = run.file;
        mem.0.lock().unwrap().1.get_mut(&file).unwrap()[40] ^= 1;
        assert_eq!(run.get(&ids[0]).unwrap_err().kind, ErrorKind::Corrupt);
    }

    #[test]
    fn a_set_with_runs_has_what_was_added() {
        let scratch: Arc<dyn Scratch> = Arc::new(Mem::default());
        let mut set = IdSet::new(&scratch, 10);
        let id = |i: u32| ObjId::of(&i.to_le_bytes());
        for i in 0..95 {
            set.add(&id(i)).unwrap();
        }
        assert!(set.runs.len() <= 4);
        // Some come again.
        (20..60).for_each(|i| set.add(&id(i)).unwrap());
        assert!((0..95).all(|i| set.has(&id(i)).unwrap()));
        assert!((95..200).all(|i| !set.has(&id(i)).unwrap()));
    }
}
