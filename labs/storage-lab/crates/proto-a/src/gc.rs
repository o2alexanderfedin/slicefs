//! The garbage collection.
//!
//! 1. `begin` seals the active pack. Later packs are never swept. It looks for
//!    packs that nobody knows, and notes the objects that no head has yet.
//! 2. `feed` writes the live ids to a sorted file.
//! 3. `finish` merges the runs with the live ids into one new run and a list
//!    of dead entries. Other calls go on; what they use is pinned.
//! 4. Under the gate, the new run and the pins take the place of the old
//!    runs. This is the only moment that a call can wait for.
//! 5. The live objects of a pack that is half dead are copied.
//! 6. The dead places go to a new Dead file, and the head names it. This is
//!    the retire step.
//! 7. Only then the bytes go (the purge): a pack with no live object is
//!    removed, and of the others the dead ranges are punched where the backend
//!    can.
//!
//! A newer session does not use an entry that the Dead file has. So a purge of
//! an older session that comes late takes nothing away that a newer one
//! needs, and an older session that is fenced retires nothing. An Idx file
//! never changes. A crash at any time is safe: an object is durable in its new
//! pack before its old place is retired.

use crate::files::{FileKey, FileStore, Ns, ReadReq};
use crate::index::{Run, all_of};
use crate::pack;
use crate::sorted::{ENTRY, ID, Loc, Merge, PLACE, Sorted, Writer, by_place, entry, parse, place};
use crate::store::{NewRecord, Store};
use lab_facade::{ErrorKind, GcReport, ObjId, Result, StoreError, names};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The pins and the dead entries that are in RAM at once.
const IN_RAM: usize = 32 * 1024;
/// The bytes that a copy reads at once.
const COPY: usize = 4 << 20;
/// More files than this of one set become one file.
const SET_FILES: usize = 16;
/// The packs that one call removes.
const REMOVE: usize = 500;

/// A set of ids of any size: what is in RAM has a limit.
#[derive(Default)]
struct IdSet {
    ram: BTreeSet<ObjId>,
    files: Vec<Sorted>,
}

/// The objects that were put and that no head has yet (S3-04). They are in
/// groups. A commit starts a new group, and with Ok it ends the older ones.
#[derive(Default)]
pub struct Hold {
    /// The number of the last group.
    pub now: u64,
    groups: Vec<(u64, IdSet)>,
    /// The writing calls that run, and the group of their start.
    pub writes: BTreeMap<u64, u64>,
}

/// What the calls of the session and a GC share.
#[derive(Default)]
pub struct Gate {
    pub calls: u64,
    /// The objects of the calls that run now. A batch has a limit.
    pub running: HashMap<u64, Vec<ObjId>>,
    /// Packs below this one are swept by the GC that is on.
    sweep: Option<u64>,
    pins: BTreeMap<ObjId, Loc>,
    /// More pins, in sorted files that can be runs.
    more: Vec<Sorted>,
    pub hold: Hold,
    /// Each `gc_begin` that runs: the objects of every call are noted.
    reads: BTreeMap<u64, IdSet>,
    /// Files that a GC can still read. They go when it ends.
    trash: Vec<Sorted>,
}

/// The GC of the session.
#[derive(Default)]
pub struct GcBox {
    tickets: u64,
    now: Option<Gc>,
    /// Dead entries that are out of the index and not cleaned yet.
    pending: Vec<Cleanup>,
}

struct Gc {
    ticket: u64,
    boundary: u64,
    last: Option<ObjId>,
    live: Writer,
    live_file: Option<Sorted>,
    /// The objects that survive beside the live set.
    hold: Vec<Sorted>,
    /// The entries are out of the index.
    swapped: bool,
}

/// What is left to do after the swap.
struct Cleanup {
    /// Files of dead entries that sort by place.
    dead: Vec<Sorted>,
    /// The pins: these entries of `dead` are not dead.
    pins: Vec<Sorted>,
    report: GcReport,
    old: Vec<Arc<Run>>,
    /// The new Dead file.
    retired: Option<Retired>,
}

struct Retired {
    /// `None`: no place is dead.
    file: Option<Sorted>,
    report: GcReport,
    /// The packs that stay and that have new dead places.
    punch: BTreeSet<u64>,
    /// The mark of the copies.
    mark: Option<(u64, u64)>,
}

fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// Writes sorted records to a new file.
fn write_sorted(fs: &dyn FileStore, key: FileKey, recs: &[[u8; ENTRY]]) -> Result<Sorted> {
    let mut w = Writer::new(key, ENTRY);
    for part in recs.chunks(1024) {
        w.push(fs, &part.concat())?;
    }
    w.finish(fs)
}

/// Dead entries on their way to sorted files.
struct Dead<'a> {
    store: &'a Store,
    ram: Vec<[u8; ENTRY]>,
    files: Vec<Sorted>,
}

impl Dead<'_> {
    fn add(&mut self, e: &[u8]) -> Result<()> {
        self.ram.push(by_place(e));
        if self.ram.len() >= IN_RAM {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.ram.is_empty() {
            return Ok(());
        }
        self.ram.sort_unstable();
        self.files.push(self.store.spool(&self.ram)?);
        self.ram.clear();
        Ok(())
    }

    /// The files, at most `SET_FILES`: they are merged in rounds.
    fn end(mut self) -> Result<Vec<Sorted>> {
        self.flush()?;
        let fs = &*self.store.fs;
        while self.files.len() > SET_FILES {
            let mut next = Vec::new();
            for part in self.files.chunks(SET_FILES) {
                let cursors = part.iter().map(|s| s.cursor(fs, None));
                let mut all = Merge::new(cursors.collect::<Result<_>>()?, PLACE);
                let key = FileKey::new(Ns::Spool, self.store.number());
                let mut w = Writer::new(key, ENTRY);
                while let Some(e) = all.peek() {
                    w.push(fs, e)?;
                    all.step()?;
                }
                next.push(w.finish(fs)?);
            }
            self.store.drop_files(&self.files);
            self.files = next;
        }
        Ok(self.files)
    }
}

impl Store {
    fn spool(&self, recs: &[[u8; ENTRY]]) -> Result<Sorted> {
        let key = FileKey::new(Ns::Spool, self.number());
        write_sorted(&*self.fs, key, recs)
    }

    fn spool_ids(&self, ids: &BTreeSet<ObjId>) -> Result<Sorted> {
        let key = FileKey::new(Ns::Spool, self.number());
        let mut w = Writer::new(key, ID);
        let all: Vec<u8> = ids.iter().flat_map(|id| id.0).collect();
        for part in all.chunks(ID * 1024) {
            w.push(&*self.fs, part)?;
        }
        w.finish(&*self.fs)
    }

    /// Adds ids to a set. What is in RAM goes to a file when it is much.
    /// Gives the files that are not in use any more.
    fn add_ids(&self, set: &mut IdSet, ids: &[ObjId], trash: &mut Vec<Sorted>) -> Result<()> {
        set.ram.extend(ids.iter().copied());
        if set.ram.len() >= IN_RAM {
            self.spill_ids(set, trash)?;
        }
        Ok(())
    }

    fn spill_ids(&self, set: &mut IdSet, trash: &mut Vec<Sorted>) -> Result<()> {
        if set.ram.is_empty() {
            return Ok(());
        }
        set.files.push(self.spool_ids(&set.ram)?);
        set.ram.clear();
        if set.files.len() > SET_FILES {
            let fs = &*self.fs;
            let cursors = set.files.iter().map(|s| s.cursor(fs, None));
            let mut all = Merge::new(cursors.collect::<Result<_>>()?, ID);
            let mut w = Writer::new(FileKey::new(Ns::Spool, self.number()), ID);
            let mut last = [0; ID];
            while let Some(id) = all.peek() {
                if *id != last {
                    last.copy_from_slice(id);
                    w.push(fs, id)?;
                }
                all.step()?;
            }
            let one = w.finish(fs)?;
            trash.append(&mut std::mem::replace(&mut set.files, vec![one]));
        }
        Ok(())
    }

    /// Keeps objects until a commit that starts later.
    pub fn hold(&self, g: &mut Gate, ids: &[ObjId]) -> Result<()> {
        let now = g.hold.now;
        let groups = &mut g.hold.groups;
        if groups.last().is_none_or(|(n, _)| *n != now) {
            groups.push((now, IdSet::default()));
        }
        match groups.last_mut() {
            Some((_, set)) => self.add_ids(set, ids, &mut g.trash),
            None => Ok(()),
        }
    }

    /// Notes the objects of a call that runs beside a `gc_begin`.
    pub fn note_read(&self, g: &mut Gate, ids: &[ObjId]) -> Result<()> {
        let Gate { reads, trash, .. } = g;
        let mut sets = reads.values_mut();
        sets.try_for_each(|set| self.add_ids(set, ids, trash))
    }

    /// A commit starts. Gives the first group that its Ok does not end: one
    /// that a call which runs now can still add to.
    pub fn hold_until(&self) -> Result<u64> {
        let mut g = self.gate.lock().unwrap();
        let Gate { hold: h, trash, .. } = &mut *g;
        let limit = h.writes.values().min().copied().unwrap_or(h.now + 1);
        h.now += 1;
        // After many failed commits: two groups are one.
        if h.groups.len() > SET_FILES {
            let (_, mut old) = h.groups.remove(0);
            h.groups[0].1.ram.append(&mut old.ram);
            h.groups[0].1.files.append(&mut old.files);
            self.add_ids(&mut h.groups[0].1, &[], trash)?;
        }
        Ok(limit)
    }

    /// The commit gave Ok.
    pub fn release(&self, limit: u64) {
        let mut g = self.gate.lock().unwrap();
        let g = &mut *g;
        while g.hold.groups.first().is_some_and(|(n, _)| *n < limit) {
            let (_, mut set) = g.hold.groups.remove(0);
            g.trash.append(&mut set.files);
        }
        if !self.gc_on.load(Ordering::SeqCst) {
            let trash = std::mem::take(&mut g.trash);
            self.drop_files(&trash);
        }
    }

    /// Notes objects that the GC must keep.
    pub fn pin_for_gc(&self, g: &mut Gate, hits: &[(ObjId, Loc)]) -> Result<()> {
        let Some(sweep) = g.sweep else {
            return Ok(());
        };
        let old = hits.iter().filter(|(_, l)| l.pack < sweep);
        g.pins.extend(old.copied());
        if g.pins.len() >= IN_RAM {
            self.spill(g)?;
        }
        Ok(())
    }

    /// Writes the pins to a file that can be a run.
    fn spill(&self, g: &mut Gate) -> Result<()> {
        if g.pins.is_empty() {
            return Ok(());
        }
        let recs: Vec<_> = g.pins.iter().map(|(id, l)| entry(id, l)).collect();
        let key = FileKey::new(Ns::Run, self.number());
        g.more.push(write_sorted(&*self.fs, key, &recs)?);
        g.pins.clear();
        Ok(())
    }

    pub fn gc_begin(&self) -> Result<u64> {
        let me = {
            // From here on the objects of every call survive.
            let mut g = self.gate.lock().unwrap();
            g.calls += 1;
            let me = g.calls;
            let running: Vec<Vec<ObjId>> = g.running.values().cloned().collect();
            let mut set = IdSet::default();
            for ids in running {
                self.add_ids(&mut set, &ids, &mut g.trash)?;
            }
            g.reads.insert(me, set);
            me
        };
        let done = self.begin(me);
        if done.is_err()
            && let Some(mut set) = self.gate.lock().unwrap().reads.remove(&me)
        {
            self.drop_files(&std::mem::take(&mut set.files));
        }
        done
    }

    fn begin(&self, me: u64) -> Result<u64> {
        self.fence("gc_begin")?;
        let mut b = self.gc.lock().unwrap();
        if let Some(old) = b.now.take() {
            self.drop_files(&old.live_file.map_or(Vec::new(), |f| vec![f]));
        }
        let boundary = self.seal_for_gc()?;
        self.find_late_packs()?;
        let (hold, old) = {
            let mut g = self.gate.lock().unwrap();
            let g = &mut *g;
            // No GC reads these any more.
            let mut old = std::mem::take(&mut g.trash);
            old.append(&mut g.more);
            g.pins.clear();
            g.sweep = Some(boundary);
            // A call that looked before this looks again, and then it pins.
            self.index.swap();
            let mut hold = Vec::new();
            if let Some(mut set) = g.reads.remove(&me) {
                self.spill_ids(&mut set, &mut g.trash)?;
                hold.extend(set.files.iter().copied());
                g.trash.append(&mut set.files);
            }
            for (_, set) in &mut g.hold.groups {
                self.spill_ids(set, &mut g.trash)?;
                hold.extend(set.files.iter().copied());
            }
            (hold, old)
        };
        self.drop_files(&old);
        b.tickets += 1;
        let ticket = b.tickets;
        b.now = Some(Gc {
            ticket,
            boundary,
            last: None,
            live: Writer::new(FileKey::new(Ns::Spool, self.number()), ID),
            live_file: None,
            hold,
            swapped: false,
        });
        Ok(ticket)
    }

    /// Temporary files that no one needs. What stays goes at the next open.
    fn drop_files(&self, files: &[Sorted]) {
        let keys: Vec<FileKey> = files.iter().map(|f| f.key).collect();
        let _ = self.fs.remove(&keys);
    }

    pub fn gc_feed(&self, ticket: u64, ids: &[ObjId]) -> Result<()> {
        self.fence("gc_feed")?;
        let mut b = self.gc.lock().unwrap();
        let Some(gc) = b.now.as_mut().filter(|g| g.ticket == ticket) else {
            return err(ErrorKind::NotFound, "gc_feed");
        };
        let up = ids.is_sorted() && gc.last.is_none_or(|l| ids.first().is_none_or(|f| l <= *f));
        if !up || gc.live_file.is_some() {
            return err(ErrorKind::Unsupported, "gc_feed");
        }
        let recs: Vec<u8> = ids.iter().flat_map(|id| id.0).collect();
        gc.live.push(&*self.fs, &recs)?;
        gc.last = ids.last().copied().or(gc.last);
        Ok(())
    }

    pub fn gc_finish(&self, ticket: u64, device: bool) -> Result<GcReport> {
        self.fence("gc_finish")?;
        let mut b = self.gc.lock().unwrap();
        let b = &mut *b;
        let Some(gc) = b.now.as_mut().filter(|g| g.ticket == ticket) else {
            return err(ErrorKind::NotFound, "gc_finish");
        };
        if device {
            return err(ErrorKind::Unsupported, "gc_finish");
        }
        if !gc.swapped {
            let c = self.sweep(gc)?;
            b.pending.push(c);
            gc.swapped = true;
        }
        let mut report = GcReport::default();
        while let Some(c) = b.pending.first_mut() {
            let done = self.clean_packs(c)?;
            report.removed_objects += done.removed_objects;
            report.removed_bytes += done.removed_bytes;
            report.copied_bytes += done.copied_bytes;
            let c = b.pending.remove(0);
            self.drop_files(&c.dead);
        }
        let live = gc.live_file;
        b.now = None;
        self.drop_files(&live.map_or(Vec::new(), |f| vec![f]));
        let trash = std::mem::take(&mut self.gate.lock().unwrap().trash);
        self.drop_files(&trash);
        self.gc_on.store(false, Ordering::SeqCst);
        Ok(report)
    }

    /// Takes the dead entries out of the index.
    fn sweep(&self, gc: &mut Gc) -> Result<Cleanup> {
        let fs = &*self.fs;
        let live = match gc.live_file {
            Some(f) => f,
            None => *gc.live_file.insert(gc.live.finish(fs)?),
        };
        let is_old = |r: &Arc<Run>| r.packs.iter().all(|p| *p < gc.boundary);
        let old: Vec<Arc<Run>> = self.index.runs().into_iter().filter(is_old).collect();
        let mut kept = Writer::new(FileKey::new(Ns::Run, self.number()), ENTRY);
        let mut dead = Dead {
            store: self,
            ram: Vec::new(),
            files: Vec::new(),
        };
        let mut report = GcReport::default();
        // A merge join of two sorted lists: no lookup per object.
        let mut all = self.index.merged(&old)?;
        let keep = gc.hold.iter().chain([&live]);
        let keep = keep.map(|s| s.cursor(fs, None));
        let mut alive = Merge::new(keep.collect::<Result<_>>()?, ID);
        let gone = self.index.dead();
        let raw = old.iter().any(|r| r.raw);
        let mut last: Option<(ObjId, Loc)> = None;
        while let Some(e) = all.peek() {
            let (id, loc) = parse(e);
            if self.index.gone(raw, gone.as_ref(), e)? {
                all.step()?;
                continue;
            }
            if let Some((l, l_loc)) = last
                && l == id
            {
                // An older place of the same object.
                if l_loc != loc {
                    dead.add(e)?;
                }
            } else {
                last = Some((id, loc));
                while alive.peek().is_some_and(|a| *a < id.0[..]) {
                    alive.step()?;
                }
                if alive.peek() == Some(&id.0[..]) {
                    kept.push(fs, e)?;
                } else {
                    dead.add(e)?;
                    report.removed_objects += 1;
                    report.removed_bytes += u64::from(loc.stored);
                }
            }
            all.step()?;
        }
        let dead = dead.end()?;
        let file = kept.finish(fs)?;
        // The new run has all that is left of these packs.
        let packs = old.iter().flat_map(|r| r.packs.iter().copied());
        let packs: BTreeSet<u64> = packs.collect();
        let kept = Arc::new(Run {
            file,
            packs: packs.into_iter().collect(),
            raw: false,
        });
        let mut new = Vec::new();
        let mut g = self.gate.lock().unwrap();
        self.spill(&mut g)?;
        let pins = std::mem::take(&mut g.more);
        for file in &pins {
            let (file, packs, raw) = (*file, Vec::new(), false);
            new.push(Arc::new(Run { file, packs, raw }));
        }
        if kept.file.count > 0 {
            new.push(kept);
        }
        self.index.replace(&old, new, true);
        g.sweep = None;
        Ok(Cleanup {
            dead,
            pins,
            report,
            old,
            retired: None,
        })
    }

    /// The dead places in order: the ones of the Dead file that counts now
    /// (`Was`), and the ones of this GC. A place can come more than once.
    fn each_dead(
        &self,
        c: &Cleanup,
        pins: &[Sorted],
        f: &mut dyn FnMut(&[u8], Dying) -> Result<()>,
    ) -> Result<()> {
        let fs = &*self.fs;
        let open = |files: &[Sorted]| -> Result<Merge<'_>> {
            let cursors = files.iter().map(|s| s.cursor(fs, None));
            Ok(Merge::new(cursors.collect::<Result<_>>()?, PLACE))
        };
        let was: Vec<Sorted> = self.index.dead().into_iter().collect();
        let mut was = open(&was)?;
        let mut dead = open(&c.dead)?;
        let mut pins = open(pins)?;
        loop {
            let old = match (was.peek(), dead.peek()) {
                (None, None) => return Ok(()),
                (Some(a), Some(b)) => a[..PLACE] <= b[..PLACE],
                (a, _) => a.is_some(),
            };
            if old {
                if let Some(d) = was.peek() {
                    f(d, Dying::Was)?;
                }
                was.step()?;
                continue;
            }
            if let Some(d) = dead.peek() {
                while pins.peek().is_some_and(|p| p[..PLACE] < d[..PLACE]) {
                    pins.step()?;
                }
                let pinned = pins.peek() == Some(d);
                f(d, if pinned { Dying::Pinned } else { Dying::New })?;
            }
            dead.step()?;
        }
    }

    /// Writes the new Dead file, and before that the copies of what is live in
    /// the packs that go. It can run again after an error.
    fn retire(&self, c: &Cleanup) -> Result<Retired> {
        let fs = &*self.fs;
        let mut pins = Vec::new();
        for p in &c.pins {
            let mut recs: Vec<_> = all_of(fs, p)?.iter().map(|e| by_place(e)).collect();
            recs.sort_unstable();
            pins.push(self.spool(&recs)?);
        }
        let mut report = c.report;
        let mut moved = Dead {
            store: self,
            ram: Vec::new(),
            files: Vec::new(),
        };
        let mut punch = BTreeSet::new();
        let mut group = Group::default();
        self.each_dead(c, &pins, &mut |d, how| {
            let (pack, off) = place(d);
            if pack != group.pack {
                let full = std::mem::take(&mut group);
                self.copy_pack(&full, &mut moved, &mut punch, &mut report)?;
                group.pack = pack;
            }
            match how {
                Dying::Pinned => {
                    report.removed_objects = report.removed_objects.saturating_sub(1);
                    let stored = u32::from_be_bytes(std::array::from_fn(|i| d[ENTRY - 8 + i]));
                    report.removed_bytes = report.removed_bytes.saturating_sub(stored.into());
                }
                _ => {
                    group.new |= how == Dying::New;
                    group.dead.insert(off);
                }
            }
            Ok(())
        })?;
        self.copy_pack(&group, &mut moved, &mut punch, &mut report)?;
        let moved = moved.end()?;
        let mut mark = None;
        if !moved.is_empty() {
            // The copies are durable before the first old place is retired.
            mark = self.barrier()?;
        }
        // A pack that this session does not know can be there: a list can
        // leave it out. Only the places of a pack that is gone are dropped.
        let known = self.packs_now();
        let mut pack = (0, false);
        let mut there = |num: u64| -> Result<bool> {
            if pack.0 != num {
                let there =
                    known.contains(&num) || fs.len(FileKey::new(Ns::Pack, num))?.is_some();
                pack = (num, there);
            }
            Ok(pack.1)
        };
        let key = FileKey::new(Ns::Dead, self.number());
        let mut w = Writer::new(key, ENTRY);
        let mut last = [0; PLACE];
        let mut add = |d: &[u8]| -> Result<()> {
            if d[..PLACE] != last && there(place(d).0)? {
                last.copy_from_slice(&d[..PLACE]);
                w.push(fs, d)?;
            }
            Ok(())
        };
        let cursors = moved.iter().map(|s| s.cursor(fs, None));
        let mut moved_all = Merge::new(cursors.collect::<Result<_>>()?, PLACE);
        self.each_dead(c, &pins, &mut |d, how| {
            if how == Dying::Pinned {
                return Ok(());
            }
            while let Some(m) = moved_all.peek().filter(|m| m[..PLACE] < d[..PLACE]) {
                add(m)?;
                moved_all.step()?;
            }
            add(d)
        })?;
        while let Some(m) = moved_all.peek() {
            add(m)?;
            moved_all.step()?;
        }
        let file = w.finish(fs)?;
        let file = (file.count > 0).then_some(file);
        if let Some(f) = &file {
            fs.seal(f.key)?;
        }
        self.drop_files(&pins);
        self.drop_files(&moved);
        Ok(Retired {
            file,
            report,
            punch,
            mark,
        })
    }

    /// Retires the dead places and then removes their bytes. It can run again
    /// after an error.
    fn clean_packs(&self, c: &mut Cleanup) -> Result<GcReport> {
        let r = match c.retired.take() {
            Some(r) => r,
            None => self.retire(c)?,
        };
        let done = self.purge(c, &r);
        let report = r.report;
        c.retired = Some(r);
        done?;
        self.meter().add(names::GC_COPY_BYTES, report.copied_bytes);
        Ok(report)
    }

    fn purge(&self, c: &Cleanup, r: &Retired) -> Result<()> {
        let fs = &*self.fs;
        let (one, root) = self.publisher("gc_finish")?;
        let num = r.file.map(|f| f.key.num);
        if root.dead != num {
            let mut next = root.next();
            next.dead = num;
            next.mark = next.mark.max(r.mark);
            next.gc = self.number();
            self.publish(&one, next)?;
        }
        drop(one);
        let was = self.index.dead();
        self.index.set_dead(r.file);
        if let Some(f) = &r.file {
            let mut group = Group::default();
            let mut gone = Vec::new();
            let mut all = f.cursor(fs, None)?;
            loop {
                let next = all.peek().map(place);
                if next.is_none_or(|(pack, _)| pack != group.pack) {
                    let full = std::mem::take(&mut group);
                    self.purge_pack(&full, r, &mut gone)?;
                    if gone.len() >= REMOVE {
                        self.remove_packs(&mut gone)?;
                    }
                }
                let Some((pack, off)) = next else { break };
                group.pack = pack;
                group.dead.insert(off);
                all.step()?;
            }
            self.remove_packs(&mut gone)?;
        }
        let known = self.packs_now();
        self.index.save(self.epoch, self.last_gc(), &known)?;
        // The old runs are out of the manifest, and the old Dead file is out
        // of the head.
        self.index.forget(&c.old)?;
        let was = was.filter(|w| Some(w.key.num) != num);
        let _ = fs.remove(&was.map_or(Vec::new(), |w| vec![w.key]));
        Ok(())
    }

    /// The pack goes first: an Idx file with no pack counts for nothing.
    fn remove_packs(&self, gone: &mut Vec<u64>) -> Result<()> {
        for ns in [Ns::Pack, Ns::Idx] {
            let keys: Vec<FileKey> = gone.iter().map(|n| FileKey::new(ns, *n)).collect();
            self.fs.remove(&keys)?;
        }
        let mut known = self.known.lock().unwrap();
        for num in gone.drain(..) {
            known.remove(&num);
        }
        Ok(())
    }

    /// The Idx file of a pack. `None`: there is none, or it is damaged.
    fn idx_of(&self, pack: u64) -> Result<Option<Sorted>> {
        match Sorted::open(&*self.fs, FileKey::new(Ns::Idx, pack), ENTRY) {
            Err(e) if e.kind == ErrorKind::Corrupt => Ok(None),
            r => r,
        }
    }

    fn purge_pack(&self, g: &Group, r: &Retired, gone: &mut Vec<u64>) -> Result<()> {
        if g.dead.is_empty() || !self.known.lock().unwrap().contains(&g.pack) {
            return Ok(());
        }
        let Some(idx) = self.idx_of(g.pack)? else {
            if self.fs.len(FileKey::new(Ns::Pack, g.pack))?.is_none() {
                // An older session removed it late.
                self.known.lock().unwrap().remove(&g.pack);
            }
            return Ok(());
        };
        // The places count, not their number.
        let may_go = idx.count <= g.dead.len() as u64;
        let block = self.fs.info(Ns::Pack).punch;
        if !may_go && (block.is_none() || !r.punch.contains(&g.pack)) {
            return Ok(());
        }
        let all = all_of(&*self.fs, &idx)?;
        let locs = all.iter().map(|e| parse(e).1);
        let dead = locs.filter(|l| g.dead.contains(&l.off));
        let mut dead: Vec<_> = dead.map(|l| (l.off, u64::from(l.stored))).collect();
        if dead.len() == all.len() {
            gone.push(g.pack);
            return Ok(());
        }
        let Some(block) = block else {
            return Ok(());
        };
        dead.sort_unstable();
        let ranges = holes(&dead, block);
        self.fs.punch(FileKey::new(Ns::Pack, g.pack), &ranges)
    }

    /// Copies what is live in a pack that is half dead.
    fn copy_pack(
        &self,
        g: &Group,
        moved: &mut Dead<'_>,
        punch: &mut BTreeSet<u64>,
        report: &mut GcReport,
    ) -> Result<()> {
        if !g.new || !self.known.lock().unwrap().contains(&g.pack) {
            return Ok(());
        }
        let Some(idx) = self.idx_of(g.pack)? else {
            return Ok(());
        };
        let mut live = Vec::new();
        let mut bytes = [0u64; 2];
        for e in all_of(&*self.fs, &idx)? {
            let loc = parse(&e).1;
            let is_dead = g.dead.contains(&loc.off);
            bytes[usize::from(is_dead)] += u64::from(loc.stored);
            if !is_dead {
                live.push(e);
            }
        }
        if live.is_empty() {
            return Ok(());
        }
        // A pack that is half dead is worth a copy.
        if bytes[1] >= bytes[0] && self.copy(&live, report)? {
            return live.iter().try_for_each(|e| moved.add(e));
        }
        punch.insert(g.pack);
        Ok(())
    }

    /// Copies live records to the active pack. False: a record is wrong, or
    /// the index does not know it, so the pack stays.
    fn copy(&self, live: &[[u8; ENTRY]], report: &mut GcReport) -> Result<bool> {
        let mut list: Vec<(ObjId, Loc)> = live.iter().map(|e| parse(e)).collect();
        list.sort_unstable_by_key(|(_, l)| l.off);
        let mut rest = &list[..];
        while !rest.is_empty() {
            let mut n = 0;
            let mut bytes = 0;
            while n < rest.len() && (n == 0 || bytes < COPY) && n < 1024 {
                bytes += rest[n].1.stored as usize;
                n += 1;
            }
            let (part, after) = rest.split_at(n);
            rest = after;
            let ids: Vec<ObjId> = part.iter().map(|(id, _)| *id).collect();
            let mut now = Vec::new();
            self.index.find(&ids, &mut now)?;
            if now.contains(&None) {
                return Ok(false);
            }
            // One that is in another place already was copied before.
            let part = part.iter().zip(now).filter(|(p, n)| *n == Some(p.1));
            let part: Vec<(ObjId, Loc)> = part.map(|(p, _)| *p).collect();
            let Some((new, data)) = self.records(&part)? else {
                return Ok(false);
            };
            if !new.is_empty() {
                self.append(&new, &data)?;
                report.copied_bytes += data.len() as u64;
            }
        }
        Ok(true)
    }

    /// Reads records and checks them.
    fn records(&self, part: &[(ObjId, Loc)]) -> Result<Option<(Vec<NewRecord>, Vec<u8>)>> {
        for _ in 0..3 {
            let reqs: Vec<ReadReq> = part
                .iter()
                .map(|(_, l)| ReadReq {
                    key: FileKey::new(Ns::Pack, l.pack),
                    off: l.off,
                    len: l.stored,
                })
                .collect();
            let mut new = Vec::new();
            let mut data = Vec::new();
            self.fs.read_ranges(&reqs, &mut |i, d| {
                let (id, l) = part[i];
                if let Some(d) = d.filter(|d| pack::open_object(&id, d).is_some()) {
                    data.extend_from_slice(d);
                    new.push(NewRecord {
                        id,
                        raw: l.raw,
                        stored: l.stored,
                    });
                }
                Ok(())
            })?;
            if new.len() == part.len() {
                return Ok(Some((new, data)));
            }
        }
        Ok(None)
    }
}

/// How a place of a pack is dead.
#[derive(Clone, Copy, PartialEq)]
enum Dying {
    /// Since an earlier GC.
    Was,
    New,
    /// A call used it after the sweep began, so it is not dead.
    Pinned,
}

/// The dead places of one pack.
#[derive(Default)]
struct Group {
    pack: u64,
    dead: HashSet<u64>,
    /// This GC has some of them.
    new: bool,
}

/// The whole blocks in dead records. Records that touch are one range.
fn holes(dead: &[(u64, u64)], block: u64) -> Vec<(u64, u64)> {
    let mut joined: Vec<(u64, u64)> = Vec::new();
    for (off, len) in dead {
        match joined.last_mut() {
            Some((_, end)) if *end == *off => *end += len,
            _ => joined.push((*off, off + len)),
        }
    }
    let inner = joined.into_iter().map(|(a, b)| {
        let (a, b) = (a.next_multiple_of(block), b / block * block);
        (a, b.saturating_sub(a))
    });
    inner.filter(|(_, len)| *len > 0).collect()
}
