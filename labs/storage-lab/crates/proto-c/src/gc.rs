//! The GC of the engine.
//!
//! 1. `begin` takes in the packs that only the list knows and writes the open
//!    pack. Every later put is in a pack with a higher number, and a sweep
//!    never looks at those. From now on each put and each get notes its ids.
//!    The puts that no commit covers are noted already.
//! 2. `feed` adds sorted live ids to a scratch file.
//! 3. `finish` walks the index and the live ids together and makes a new
//!    index of what survives. Then, under the lock, it adds the noted ids
//!    and puts the new index in place. From here on a dead object is not
//!    found, so a put stores it again.
//! 4. Packs with many dead bytes are copied, and the copies are durable
//!    before the index names them.
//! 5. The packs to remove are published in the root `Doomed`. A newer Writer
//!    makes this fail. Only then they are removed.
//!
//! A list of packs is never trusted: a GC removes only packs that the index
//! knew at `begin`. A pack that does not read goes only when no live object
//! is missing.
//!
//! A suspect pack can be lost. While a live object of it does not read, a GC
//! keeps that pack, each pack that has an older copy of such an object, and
//! each pack whose table does not read.

use crate::engine::{GcId, GcPace};
use crate::host::{HostEngine, PackMeta, builder, is_cut, read_table};
use crate::index::{self, Merge, Run, new_file};
use crate::lower::{PackId, PartWriter, Scratch};
use crate::pack::{self, ID, Loc, check, corrupt, id_at, short_hash, u32_at};
use crate::pins::Pins;
use crate::root::err;
use lab_facade::{Epoch, ErrorKind, GcReport, ObjId, Result, StoreError};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// The entries that are looked at together.
const PAGE: usize = 4096;
/// More live ids than this for one page are filtered early.
const MANY: usize = 16 * PAGE;
/// The most packs that one value of `Doomed` names.
const DOOMED: usize = 4096;
/// The count and the hash of a frame of live ids.
const FRAME: usize = 20;

/// A GC that runs.
pub struct GcState {
    pub id: u64,
    /// The packs below this number are swept.
    bound: u64,
    /// The packs of puts that no commit covers. They are not swept.
    uncommitted: BTreeSet<u64>,
    pub touched: Pins,
    /// The ids that came in since the sweep looked at `touched`.
    fresh: Option<Vec<ObjId>>,
    job: Arc<Mutex<Job>>,
}

impl GcState {
    /// Pins ids.
    pub fn touch(&mut self, ids: &[ObjId]) {
        self.touched.add(ids);
        if let Some(fresh) = &mut self.fresh {
            fresh.extend(ids);
        }
    }
}

/// The live set, and what was done so far.
struct Job {
    scratch: Arc<dyn Scratch>,
    /// A file of frames: a count, a hash of the ids, the ids.
    name: Option<String>,
    len: u64,
    last: Option<ObjId>,
    report: GcReport,
    /// Packs whose write was cut.
    left: Vec<PackId>,
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(n) = &self.name {
            // The next open as Writer removes what stays.
            let _ = self.scratch.remove(n);
        }
    }
}

impl Job {
    /// After an error nothing is added.
    fn add(&mut self, ids: &[ObjId]) -> Result<()> {
        let first = ids.first();
        if !ids.is_sorted() || first.is_some_and(|f| self.last.is_some_and(|l| *f < l)) {
            return err(ErrorKind::Unsupported, "gc_feed");
        }
        if ids.is_empty() {
            return Ok(());
        }
        let name = match &self.name {
            Some(n) => n.clone(),
            None => {
                let n = new_file(&*self.scratch, "live")?;
                self.name = Some(n.clone());
                n
            }
        };
        let data: Vec<u8> = ids.iter().flat_map(|id| id.0).collect();
        let mut frame = (ids.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(&short_hash(&data));
        frame.extend(data);
        self.scratch.write(&name, self.len, &frame)?;
        self.len += frame.len() as u64;
        self.last = ids.last().copied();
        Ok(())
    }
}

/// Walks the live set. It holds one frame.
struct Live<'a> {
    job: &'a Job,
    at: u64,
    frame: std::vec::IntoIter<ObjId>,
    now: Option<ObjId>,
}

impl<'a> Live<'a> {
    fn new(job: &'a Job) -> Result<Self> {
        let mut l = Live {
            job,
            at: 0,
            frame: Vec::new().into_iter(),
            now: None,
        };
        l.step()?;
        Ok(l)
    }

    fn step(&mut self) -> Result<()> {
        self.now = self.frame.next();
        let Some(name) = &self.job.name else {
            return Ok(());
        };
        if self.now.is_some() || self.at >= self.job.len {
            return Ok(());
        }
        let scratch = &self.job.scratch;
        let start = self.at + FRAME as u64;
        let mut head = [0; FRAME];
        scratch.read(name, self.at, &mut head)?;
        let len = u64::from(u32_at(&head, 0)) * ID as u64;
        if start + len > self.job.len {
            return Err(corrupt("gc.live"));
        }
        let mut data = vec![0; len as usize];
        scratch.read(name, start, &mut data)?;
        if short_hash(&data) != head[4..] {
            return Err(corrupt("gc.live"));
        }
        self.at = start + len;
        let ids: Vec<ObjId> = (0..data.len() / ID).map(|i| id_at(&data, i * ID)).collect();
        self.frame = ids.into_iter();
        self.now = self.frame.next();
        Ok(())
    }
}

/// Walks the live set and the pins together.
struct Keep<'a> {
    live: Live<'a>,
    pins: Merge,
    pin: Option<ObjId>,
}

impl<'a> Keep<'a> {
    fn new(job: &'a Job, pins: &index::Runs) -> Result<Self> {
        let mut k = Keep {
            live: Live::new(job)?,
            pins: Merge::new(pins, None)?,
            pin: None,
        };
        k.pin = k.pins.next()?.map(|e| e.0);
        Ok(k)
    }

    fn now(&self) -> Option<ObjId> {
        self.live.now.into_iter().chain(self.pin).min()
    }

    /// Goes past `id`. True: it is in the live set.
    fn pass(&mut self, id: ObjId) -> Result<bool> {
        let live = self.live.now == Some(id);
        while self.live.now == Some(id) {
            self.live.step()?;
        }
        if self.pin == Some(id) {
            self.pin = self.pins.next()?.map(|e| e.0);
        }
        Ok(live)
    }
}

/// What a sweep found.
struct Swept {
    /// A live id is in no pack that reads.
    missing: bool,
    base: Run,
    /// The live bytes of the swept packs.
    live: HashMap<u64, u64>,
    dead: u64,
    dead_bytes: u64,
}

/// What to do with the swept packs.
#[derive(Default)]
struct Victims {
    remove: Vec<PackId>,
    copy: Vec<PackMeta>,
}

/// A pack that a GC writes in parts.
struct Out<'a> {
    e: &'a HostEngine,
    id: PackId,
    /// Bytes that are not written yet, after `done` bytes that are.
    buf: Vec<u8>,
    done: u64,
    parts: Option<PartWriter>,
    entries: Vec<(ObjId, Loc)>,
}

impl<'a> Out<'a> {
    fn new(e: &'a HostEngine) -> Self {
        let num = e.state().new_pack();
        Out {
            e,
            id: PackId { num, len: 0 },
            buf: Vec::new(),
            done: 0,
            parts: None,
            entries: Vec::new(),
        }
    }

    fn size(&self) -> u64 {
        self.done + self.buf.len() as u64
    }

    fn full(&self, more: u64) -> bool {
        !self.entries.is_empty()
            && (self.size() + more > self.e.t.gc_pack_bytes
                || self.entries.len() >= self.e.t.pack_objects)
    }

    fn add(&mut self, id: ObjId, old: &Loc, stored: &[u8]) -> Result<()> {
        let loc = Loc {
            pack: self.id.num,
            off: self.size() as u32,
            ..*old
        };
        self.buf.extend_from_slice(stored);
        self.entries.push((id, loc));
        if self.buf.len() as u64 >= self.e.t.part_bytes {
            self.write()?;
        }
        Ok(())
    }

    fn write(&mut self) -> Result<()> {
        let mut w = match self.parts.take() {
            Some(w) => w,
            None => self.e.packs.begin(self.id)?,
        };
        let done = self.e.packs.part(&mut w, &self.buf);
        self.parts = Some(w);
        done?;
        self.done += self.buf.len() as u64;
        self.buf.clear();
        Ok(())
    }

    /// Ends the pack. The copies are durable, and then the index names them.
    /// Gives the bytes of the objects.
    fn finish(mut self) -> Result<u64> {
        let data = self.size();
        self.buf.extend(pack::table(&self.entries, data));
        self.write()?;
        if let Some(w) = &self.parts {
            self.e.packs.finish(w)?;
        }
        self.parts = None;
        self.e.state().written.push(self.id.num);
        self.e.blob_barrier()?;
        let meta = PackMeta {
            id: self.id,
            len: self.done,
            data,
        };
        let mut st = self.e.state();
        st.packs.insert(self.id.num, meta);
        st.mem.extend(self.entries.drain(..));
        // The old places are not right any more.
        st.generation += 1;
        drop(st);
        self.e.roll()?;
        Ok(data)
    }
}

impl Drop for Out<'_> {
    fn drop(&mut self) {
        if let Some(w) = self.parts.take() {
            // The next open as Writer drops what stays.
            let _ = self.e.packs.abort(&w);
        }
    }
}

impl HostEngine {
    pub fn begin(&self, ep: Epoch) -> Result<GcId> {
        self.check(ep)?;
        // A GC that ends now keeps its pins until then.
        let doomed = self.doomed.lock().unwrap();
        self.heal(&doomed)?;
        let left = self.take_in(&doomed.packs)?;
        self.seal()?;
        let job = Arc::new(Mutex::new(Job {
            scratch: self.scratch.clone(),
            name: None,
            len: 0,
            last: None,
            report: GcReport::default(),
            left,
        }));
        let mut st = self.state();
        let running: Vec<ObjId> = st.running().copied().collect();
        let id = st.next_gc;
        let mut gc = GcState {
            id,
            bound: st.bound(),
            uncommitted: st.uncommitted(),
            touched: Pins::default(),
            fresh: None,
            job,
        };
        for l in &st.layers.all {
            gc.touched.join(&l.pins);
        }
        gc.touch(&running);
        st.next_gc += 1;
        let before = st.gc.replace(gc);
        drop(st);
        drop(before);
        Ok(GcId(id))
    }

    /// The job and the bound of a GC.
    fn job(&self, gc: GcId) -> Result<(Arc<Mutex<Job>>, u64)> {
        match &self.state().gc {
            Some(g) if g.id == gc.0 => Ok((g.job.clone(), g.bound)),
            _ => err(ErrorKind::NotFound, "gc"),
        }
    }

    pub fn feed(&self, ep: Epoch, gc: GcId, ids: &[ObjId]) -> Result<()> {
        self.check(ep)?;
        let (job, _) = self.job(gc)?;
        job.lock().unwrap().add(ids)
    }

    /// Can be called again after an error: the live set and the pins stay.
    pub fn finish(&self, ep: Epoch, gc: GcId, pace: GcPace, device: bool) -> Result<GcReport> {
        self.check(ep)?;
        let mut doomed = self.doomed.lock().unwrap();
        doomed.refresh(&*self.roots, ep)?;
        let (job, bound) = self.job(gc)?;
        let mut job = job.lock().unwrap();
        // What an earlier try or an earlier session published.
        self.packs.remove(&doomed.packs)?;
        let (live, missing) = self.sweep(&mut job, bound, device)?;
        let victims = self.victims(bound, &live, pace);
        let mut remove = victims.remove;
        // Packs that do not read. Nobody knows what is in them.
        let mut unread = Vec::new();
        if !missing {
            unread.extend(&job.left);
            // A part of a pack can be in the index, and a live object too.
            let st = self.state();
            let lost = st.damaged.iter().filter(|(n, _)| !st.packs.contains_key(n));
            unread.extend(lost.map(|(_, (id, _))| *id));
        }
        self.compact(&victims.copy, &mut remove, &mut job.report.copied_bytes)?;
        if !remove.is_empty() || !unread.is_empty() {
            // A newer copy of an object can be in the open pack.
            self.flush_in(&doomed)?;
            let held = {
                let st = self.state();
                st.suspect.iter().any(|n| live.contains_key(n))
            };
            if held {
                // The place of a live object can be in a pack that is lost.
                // Then an older copy is the only one.
                self.keep_older(&mut remove)?;
            } else {
                remove.extend(unread);
            }
        }
        for part in remove.chunks(DOOMED) {
            doomed.publish(&*self.roots, ep, part.to_vec(), self.proven())?;
            self.root_barrier()?;
            self.packs.remove(part)?;
            let mut st = self.state();
            for p in part {
                st.packs.remove(&p.num);
                st.damaged.remove(&p.num);
                st.suspect.remove(&p.num);
            }
        }
        {
            let mut st = self.state();
            let mut proven = std::mem::take(&mut st.proven);
            proven.keep(|from, to| {
                let pack = st.packs.range(from..to).next().is_some();
                pack || st.damaged.range(from..to).next().is_some()
            });
            st.proven = proven;
        }
        let report = job.report;
        let mut st = self.state();
        let done = match &st.gc {
            Some(g) if g.id == gc.0 => st.gc.take(),
            _ => None,
        };
        drop(st);
        drop(job);
        drop(done);
        Ok(report)
    }

    /// Leaves out each pack that can have an older copy of an object whose
    /// place is in a suspect pack. This holds the table of one pack.
    fn keep_older(&self, remove: &mut Vec<PackId>) -> Result<()> {
        let mut out = Vec::new();
        for id in remove.drain(..) {
            let pack = self.state().packs.get(&id.num).copied();
            let Some(pack) = pack else { continue };
            let entries = match read_table(&*self.packs, id, pack.len) {
                Err(e) if e.kind == ErrorKind::NotFound => Vec::new(),
                Err(e) if e.kind == ErrorKind::Corrupt => continue,
                r => r?,
            };
            let mut older = false;
            for page in entries.chunks(PAGE) {
                let ids: Vec<ObjId> = page.iter().map(|(id, _)| *id).collect();
                let (now, _) = self.find(&ids)?;
                let st = self.state();
                older |= now.iter().flatten().any(|l| st.suspect.contains(&l.pack));
            }
            if !older {
                out.push(id);
            }
        }
        *remove = out;
        Ok(())
    }

    /// Takes in the packs of older epochs that the index does not know, and
    /// gives the ones whose write was cut.
    fn take_in(&self, doomed: &[PackId]) -> Result<Vec<PackId>> {
        let doomed: HashSet<&PackId> = doomed.iter().collect();
        let mut new: HashMap<PackId, u64> = HashMap::new();
        self.packs.each(&mut |id, len| {
            let st = self.state();
            let known = st.packs.contains_key(&id.num) || st.damaged.contains_key(&id.num);
            if id.num >> 32 < self.ep.0 && !known && !doomed.contains(&id) {
                new.insert(id, len);
            }
            Ok(())
        })?;
        let mut cut = Vec::new();
        for (id, len) in new {
            // Until all its entries are in the index.
            self.state().damaged.insert(id.num, (id, len));
            let damaged = match is_cut(id, len) {
                true if !self.state().proven.has(id.num) => {
                    cut.push(id);
                    false
                }
                true => true,
                false => match self.adopt(id, len) {
                    Ok(_) => false,
                    Err(e) if e.kind == ErrorKind::Corrupt => true,
                    Err(e) if e.kind == ErrorKind::NotFound => false,
                    Err(e) => return Err(e),
                },
            };
            if !damaged {
                self.state().damaged.remove(&id.num);
            }
        }
        self.renew()?;
        cut.sort();
        Ok(cut)
    }

    /// Puts an index of the live and the pinned objects in place. Gives the
    /// live bytes of the swept packs, and if a live object is missing.
    fn sweep(&self, job: &mut Job, bound: u64, device: bool) -> Result<(HashMap<u64, u64>, bool)> {
        let _turn = self.index_turn.lock().unwrap();
        // The set of all pins stays, so a second try after an error looks at
        // all of them again.
        let (ids, runs, uncommitted) = {
            let mut st = self.state();
            let Some(g) = &mut st.gc else {
                return err(ErrorKind::NotFound, "gc");
            };
            g.fresh = Some(Vec::new());
            let runs = g.touched.runs.clone();
            (g.touched.ids(), runs, g.uncommitted.clone())
        };
        let old = {
            let mut st = self.state();
            if !st.mem.is_empty() {
                let mem = std::mem::take(&mut st.mem);
                st.runs.push(Arc::new(Run::Mem(mem)));
                st.generation += 1;
            }
            st.runs.clone()
        };
        let Swept {
            base,
            mut live,
            mut dead,
            mut dead_bytes,
            missing,
        } = self.survivors(
            job,
            &runs,
            &old,
            &|p| p < bound && !uncommitted.contains(&p),
            device,
        )?;
        let base = Arc::new(base);
        let mut pinned: HashMap<ObjId, Loc> = HashMap::new();
        let mut keep = |ids: &[ObjId]| -> Result<()> {
            for id in ids {
                if let Some(l) = index::find(&old, id)?
                    && base.find(id)?.is_none()
                    && pinned.insert(*id, l).is_none()
                {
                    *live.entry(l.pack).or_default() += u64::from(l.stored);
                    dead -= 1;
                    dead_bytes -= u64::from(l.stored);
                }
            }
            Ok(())
        };
        // Most pins are looked at with no lock.
        keep(&ids)?;
        let gone: Vec<Arc<Run>> = {
            let mut st = self.state();
            let fresh = match &mut st.gc {
                Some(g) => g.fresh.take().unwrap_or_default(),
                None => Vec::new(),
            };
            keep(&fresh)?;
            st.generation += 1;
            let new = (base.count() > 0).then_some(base);
            let gone = st.runs.splice(0..old.len(), new).collect();
            for (id, l) in pinned {
                st.mem.entry(id).or_insert(l);
            }
            gone
        };
        // This removes scratch files, so it comes after the lock.
        drop(gone);
        job.report.removed_objects += dead;
        job.report.removed_bytes += dead_bytes;
        Ok((live, missing))
    }

    /// Walks the index and the live set together.
    fn survivors(
        &self,
        job: &Job,
        pins: &index::Runs,
        old: &[Arc<Run>],
        swept: &dyn Fn(u64) -> bool,
        device: bool,
    ) -> Result<Swept> {
        let most = old.iter().map(|r| r.count()).sum();
        let mut out = builder(self, most);
        let mut all = Merge::new(old, None)?;
        let mut keep = Keep::new(job, pins)?;
        let mut missing = false;
        let mut live_bytes: HashMap<u64, u64> = HashMap::new();
        let (mut dead_count, mut dead_bytes) = (0, 0);
        loop {
            let mut page = Vec::new();
            while page.len() < PAGE
                && let Some(e) = all.next()?
            {
                page.push(e);
            }
            let (Some(first), Some(last)) = (page.first(), page.last()) else {
                break;
            };
            let (first, last) = (first.0, last.0);
            let ids: Vec<ObjId> = page.iter().map(|(id, _)| *id).collect();
            // The live ids of this page.
            let mut here: Vec<ObjId> = Vec::new();
            while let Some(id) = keep.now()
                && id <= last
            {
                let live = keep.pass(id)?;
                missing |= live && ids.binary_search(&id).is_err();
                if id >= first {
                    here.push(id);
                }
                if here.len() >= MANY {
                    here.retain(|id| ids.binary_search(id).is_ok());
                }
            }
            let dead = self.dead(&ids, &here, device);
            for ((id, l), dead) in page.into_iter().zip(dead) {
                if swept(l.pack) {
                    if dead {
                        dead_count += 1;
                        dead_bytes += u64::from(l.stored);
                        continue;
                    }
                    *live_bytes.entry(l.pack).or_default() += u64::from(l.stored);
                }
                out.add(id, l)?;
            }
        }
        Ok(Swept {
            missing: missing || keep.live.now.is_some(),
            base: out.finish()?,
            live: live_bytes,
            dead: dead_count,
            dead_bytes,
        })
    }

    /// For each id of a sorted page, if it is not live. The host checks each
    /// id that the device calls dead, and a sample of the others.
    fn dead(&self, page: &[ObjId], live: &[ObjId], device: bool) -> Vec<bool> {
        let host = |id: &ObjId| live.binary_search(id).is_err();
        if device && let Some(got) = self.offload.dead(page, live) {
            let mut look = self.offload.sample(page.len());
            look.extend((0..page.len()).filter(|i| got[*i]));
            if look.into_iter().all(|i| got[i] == host(&page[i])) {
                return got;
            }
        }
        page.iter().map(host).collect()
    }

    /// The packs with no live object, and the packs to copy.
    fn victims(&self, bound: u64, live: &HashMap<u64, u64>, pace: GcPace) -> Victims {
        let packs: Vec<PackMeta> = {
            let st = self.state();
            let mine = st.gc.as_ref().map(|g| &g.uncommitted);
            let all = st.packs.range(..bound);
            let whole = |n: &u64| !st.damaged.contains_key(n);
            all.filter(|(n, _)| mine.is_none_or(|m| !m.contains(n)) && whole(n))
                .map(|(_, p)| *p)
                .collect()
        };
        let small = |p: &PackMeta| p.data < self.t.pack_bytes as u64 / 8;
        let merge = packs.iter().filter(|p| small(p)).count() >= pace.small_packs;
        let mut v = Victims::default();
        let mut bytes = 0;
        for p in packs {
            // A live empty object has an entry here, with no bytes.
            let Some(l) = live.get(&p.id.num).copied() else {
                v.remove.push(p.id);
                continue;
            };
            let dead = p.data - l.min(p.data);
            let many = dead > 0 && dead.saturating_mul(pace.dead_one_of) >= p.data;
            if (many || (merge && small(&p))) && bytes + l <= pace.max_copy_bytes {
                bytes += l;
                v.copy.push(p);
            }
        }
        v
    }

    /// Copies the live objects of packs. `remove` gets each pack that has
    /// durable copies of all of them.
    pub fn compact(
        &self,
        packs: &[PackMeta],
        remove: &mut Vec<PackId>,
        copied: &mut u64,
    ) -> Result<()> {
        let mut out: Option<Out<'_>> = None;
        let mut ready = Vec::new();
        for p in packs {
            if self.copy_pack(p, &mut out, copied)? {
                ready.push(p.id);
            }
        }
        if let Some(o) = out {
            *copied += o.finish()?;
        }
        remove.extend(ready);
        Ok(())
    }

    /// The stored bytes after a wrong read. One wrong read is no damage.
    fn read_again(&self, pack: PackId, id: &ObjId, l: &Loc) -> Result<Option<Vec<u8>>> {
        let mut buf = vec![0; l.stored as usize];
        for _ in 0..2 {
            match self.packs.read(pack, u64::from(l.off), &mut buf) {
                Ok(n) if n == buf.len() && check(id, l, &buf).is_some() => return Ok(Some(buf)),
                Err(e) if !matches!(e.kind, ErrorKind::Corrupt | ErrorKind::NotFound) => {
                    return Err(e);
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// False: an object or the table reads wrong, so the pack must stay.
    fn copy_pack<'a>(
        &'a self,
        p: &PackMeta,
        out: &mut Option<Out<'a>>,
        copied: &mut u64,
    ) -> Result<bool> {
        // A pack that is lost stays as it is too.
        let bad = |e: &StoreError| matches!(e.kind, ErrorKind::Corrupt | ErrorKind::NotFound);
        let entries = match read_table(&*self.packs, p.id, p.len) {
            Err(e) if bad(&e) => return Ok(false),
            r => r?,
        };
        let mut whole = true;
        let end = |l: &Loc| u64::from(l.off) + u64::from(l.stored);
        for page in entries.chunks(PAGE) {
            let ids: Vec<ObjId> = page.iter().map(|(id, _)| *id).collect();
            let (now, _) = self.find(&ids)?;
            let live: Vec<(ObjId, Loc)> = page
                .iter()
                .zip(now)
                .filter(|((_, l), now)| *now == Some(*l))
                .map(|(e, _)| *e)
                .collect();
            let mut at = 0;
            while at < live.len() {
                // Near objects are one read.
                let first = u64::from(live[at].1.off);
                let mut to = at + 1;
                while to < live.len()
                    && u64::from(live[to].1.off) <= end(&live[to - 1].1) + self.t.read_gap
                    && end(&live[to].1) - first <= self.t.read_bytes
                {
                    to += 1;
                }
                let mut buf = vec![0; (end(&live[to - 1].1) - first) as usize];
                let n = match self.packs.read(p.id, first, &mut buf) {
                    Err(e) if bad(&e) => return Ok(false),
                    r => r?,
                };
                for (id, l) in &live[at..to] {
                    let from = (u64::from(l.off) - first) as usize;
                    let stored = buf[..n].get(from..from + l.stored as usize);
                    let stored = stored.filter(|d| check(id, l, d).is_some());
                    // A wrong read must not become the only copy.
                    let second = match stored {
                        Some(_) => None,
                        None => self.read_again(p.id, id, l)?,
                    };
                    let Some(stored) = stored.or(second.as_deref()) else {
                        whole = false;
                        continue;
                    };
                    if let Some(full) = out.take_if(|o| o.full(u64::from(l.stored))) {
                        *copied += full.finish()?;
                    }
                    out.get_or_insert_with(|| Out::new(self))
                        .add(*id, l, stored)?;
                }
                at = to;
            }
        }
        Ok(whole)
    }
}
