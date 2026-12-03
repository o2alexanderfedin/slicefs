//! The garbage collection.
//!
//! 1. `begin` seals the active pack. Later packs are never swept.
//! 2. `feed` writes the live ids to a sorted file.
//! 3. `finish` merges the runs with the live ids into one new run and a list
//!    of dead entries. Other calls go on; what they use is pinned.
//! 4. Under the gate, the new run and the pins take the place of the old
//!    runs. This is the only moment that a call can wait for.
//! 5. Then the packs are cleaned: a pack with no live object is removed, one
//!    that is half dead is copied, and of the others the dead ranges are
//!    punched where the backend can.
//!
//! A crash at any time is safe: an Idx file never lists a record that is
//! gone, and an object is durable in its new pack before the old one goes.
//! What a crash brings back is dead and goes in the next GC.

use crate::files::{FileKey, FileStore, Ns, ReadReq, list_all};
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
}

impl Store {
    fn spool(&self, recs: &[[u8; ENTRY]]) -> Result<Sorted> {
        let key = FileKey::new(Ns::Spool, self.number());
        write_sorted(&*self.fs, key, recs)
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
        self.fence("gc_begin")?;
        // The objects of a stream that runs now are pinned by no one, so the
        // GC waits for its end.
        let _no_stream = self.streams.write().unwrap();
        let mut b = self.gc.lock().unwrap();
        if let Some(old) = b.now.take() {
            self.drop_files(&old.live_file.map_or(Vec::new(), |f| vec![f]));
        }
        let boundary = self.seal_for_gc()?;
        let (running, more) = {
            let mut g = self.gate.lock().unwrap();
            let more = std::mem::take(&mut g.more);
            g.pins.clear();
            g.sweep = Some(boundary);
            // A call that looked before this looks again, and then it pins.
            self.index.swap();
            let running: Vec<Vec<ObjId>> = g.running.values().cloned().collect();
            (running, more)
        };
        self.drop_files(&more);
        for ids in running {
            let mut locs = Vec::new();
            self.index.find(&ids, &mut locs)?;
            let hits = ids.into_iter().zip(locs);
            let hits: Vec<_> = hits.filter_map(|(id, l)| Some((id, l?))).collect();
            self.pin_for_gc(&mut self.gate.lock().unwrap(), &hits)?;
        }
        b.tickets += 1;
        let ticket = b.tickets;
        b.now = Some(Gc {
            ticket,
            boundary,
            last: None,
            live: Writer::new(FileKey::new(Ns::Spool, self.number()), ID),
            live_file: None,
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
            self.clean_packs(c)?;
            report.removed_objects += c.report.removed_objects;
            report.removed_bytes += c.report.removed_bytes;
            report.copied_bytes += c.report.copied_bytes;
            let c = b.pending.remove(0);
            self.drop_files(&c.dead);
        }
        self.sweep_orphans(gc.boundary)?;
        let live = gc.live_file;
        b.now = None;
        self.drop_files(&live.map_or(Vec::new(), |f| vec![f]));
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
        let mut alive = live.cursor(fs, None)?;
        let mut last: Option<(ObjId, Loc)> = None;
        while let Some(e) = all.peek() {
            let (id, loc) = parse(e);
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
        dead.flush()?;
        let file = kept.finish(fs)?;
        // The new run has all that is left of these packs.
        let packs = old.iter().flat_map(|r| r.packs.iter().copied());
        let packs: BTreeSet<u64> = packs.collect();
        let kept = Arc::new(Run {
            file,
            packs: packs.into_iter().collect(),
        });
        let mut new = Vec::new();
        let mut g = self.gate.lock().unwrap();
        self.spill(&mut g)?;
        let pins = std::mem::take(&mut g.more);
        for file in &pins {
            let packs = Vec::new();
            new.push(Arc::new(Run { file: *file, packs }));
        }
        if kept.file.count > 0 {
            new.push(kept);
        }
        self.index.replace(&old, new, true);
        g.sweep = None;
        Ok(Cleanup {
            dead: dead.files,
            pins,
            report,
            old,
        })
    }

    /// The dead entries without the pins, by pack and offset.
    fn really_dead(
        &self,
        c: &Cleanup,
        pins: &[Sorted],
        f: &mut dyn FnMut(&[u8], bool) -> Result<()>,
    ) -> Result<()> {
        let fs = &*self.fs;
        let open = |files: &[Sorted]| -> Result<Merge<'_>> {
            let cursors = files.iter().map(|s| s.cursor(fs, None));
            Ok(Merge::new(cursors.collect::<Result<_>>()?, PLACE))
        };
        let mut dead = open(&c.dead)?;
        let mut pins = open(pins)?;
        while let Some(d) = dead.peek() {
            while pins.peek().is_some_and(|p| p[..PLACE] < d[..PLACE]) {
                pins.step()?;
            }
            let pinned = pins.peek() == Some(d);
            f(d, pinned)?;
            dead.step()?;
        }
        Ok(())
    }

    /// Removes the bytes of dead objects. It can run again after an error.
    fn clean_packs(&self, c: &mut Cleanup) -> Result<()> {
        let fs = &*self.fs;
        let mut pins = Vec::new();
        for p in &c.pins {
            let mut recs: Vec<_> = all_of(fs, p)?.iter().map(|e| by_place(e)).collect();
            recs.sort_unstable();
            pins.push(self.spool(&recs)?);
        }
        let mut report = c.report;
        let mut dirty = BTreeSet::new();
        self.really_dead(c, &pins, &mut |d, pinned| {
            if pinned {
                report.removed_objects = report.removed_objects.saturating_sub(1);
                let stored = u32::from_be_bytes(std::array::from_fn(|i| d[ENTRY - 8 + i]));
                report.removed_bytes = report.removed_bytes.saturating_sub(stored.into());
            } else {
                dirty.insert(place(d).0);
            }
            Ok(())
        })?;
        self.index.save(&dirty)?;
        // The old runs are out of the manifest.
        self.index.forget(&c.old)?;
        let mut group: (u64, HashSet<u64>) = (0, HashSet::new());
        let mut copied = Copied::default();
        self.really_dead(c, &pins, &mut |d, pinned| {
            let (pack, off) = place(d);
            if pack != group.0 {
                let full = std::mem::replace(&mut group, (pack, HashSet::new()));
                self.clean_pack(full.0, &full.1, &mut copied)?;
            }
            if !pinned {
                group.1.insert(off);
            }
            Ok(())
        })?;
        self.clean_pack(group.0, &group.1, &mut copied)?;
        if !copied.packs.is_empty() {
            // The copies are durable before the first pack goes.
            self.barrier()?;
            for pack in &copied.packs {
                self.remove_pack(*pack)?;
            }
        }
        report.copied_bytes += copied.bytes;
        self.meter().add(names::GC_COPY_BYTES, copied.bytes);
        self.index.save(&BTreeSet::new())?;
        self.drop_files(&pins);
        c.report = report;
        // A second run must not count again.
        c.pins.clear();
        Ok(())
    }

    /// The Idx file goes first: a pack with an Idx file is whole.
    fn remove_pack(&self, pack: u64) -> Result<()> {
        self.fs.remove(&[FileKey::new(Ns::Idx, pack)])?;
        self.fs.remove(&[FileKey::new(Ns::Pack, pack)])?;
        self.known.lock().unwrap().remove(&pack);
        Ok(())
    }

    fn clean_pack(&self, pack: u64, dead: &HashSet<u64>, copied: &mut Copied) -> Result<()> {
        if dead.is_empty() || !self.known.lock().unwrap().contains(&pack) {
            return Ok(());
        }
        let key = FileKey::new(Ns::Idx, pack);
        let Some(idx) = Sorted::open(&*self.fs, key, ENTRY)? else {
            return Ok(());
        };
        let entries = all_of(&*self.fs, &idx)?;
        let (mut live, mut gone) = (Vec::new(), Vec::new());
        let mut bytes = [0u64; 2];
        for e in entries {
            let loc = parse(&e).1;
            let is_dead = dead.contains(&loc.off);
            bytes[usize::from(is_dead)] += u64::from(loc.stored);
            if is_dead {
                gone.push((loc.off, u64::from(loc.stored)));
            } else {
                live.push(e);
            }
        }
        if live.is_empty() {
            return self.remove_pack(pack);
        }
        if gone.is_empty() {
            return Ok(());
        }
        // A pack that is half dead is worth a copy.
        if bytes[1] >= bytes[0] && self.copy(&live, copied)? {
            copied.packs.push(pack);
            return Ok(());
        }
        self.write_idx_only(pack, live)?;
        if let Some(block) = self.fs.info(Ns::Pack).punch {
            gone.sort_unstable();
            let ranges = holes(&gone, block);
            self.fs.punch(FileKey::new(Ns::Pack, pack), &ranges)?;
        }
        Ok(())
    }

    /// The new Idx file has no dead record. The index has no run of it.
    fn write_idx_only(&self, pack: u64, live: Vec<[u8; ENTRY]>) -> Result<()> {
        let key = FileKey::new(Ns::Idx, pack);
        let d = crate::sorted::encode_all(key, ENTRY, &live.concat());
        self.fs.put_durable(key, &d, false)
    }

    /// Copies live records to the active pack. False: a record is wrong, so
    /// the pack stays.
    fn copy(&self, live: &[[u8; ENTRY]], copied: &mut Copied) -> Result<bool> {
        let mut at = 0;
        let mut list: Vec<(ObjId, Loc)> = live.iter().map(|e| parse(e)).collect();
        list.sort_unstable_by_key(|(_, l)| l.off);
        while at < list.len() {
            let mut to = at;
            let mut bytes = 0;
            while to < list.len() && (to == at || bytes < COPY) && to - at < 1024 {
                bytes += list[to].1.stored as usize;
                to += 1;
            }
            let part = &list[at..to];
            at = to;
            // An entry that the index does not have is a leftover.
            let ids: Vec<ObjId> = part.iter().map(|(id, _)| *id).collect();
            let mut now = Vec::new();
            self.index.find(&ids, &mut now)?;
            let part = part.iter().zip(now);
            let part: Vec<_> = part.filter(|(p, n)| *n == Some(p.1)).collect();
            let part: Vec<(ObjId, Loc)> = part.into_iter().map(|(p, _)| *p).collect();
            let Some((new, data)) = self.records(&part)? else {
                return Ok(false);
            };
            if !new.is_empty() {
                self.append(&new, &data)?;
                copied.bytes += data.len() as u64;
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

    /// Removes packs that no Idx file knows: what a removal that failed left
    /// behind. A list that leaves names out only leaves them for later; a
    /// name that comes twice is removed twice.
    fn sweep_orphans(&self, boundary: u64) -> Result<()> {
        for num in list_all(&*self.fs, Ns::Pack)? {
            let known = self.known.lock().unwrap().contains(&num);
            if num < boundary && !known {
                self.fs.remove(&[FileKey::new(Ns::Pack, num)])?;
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Copied {
    packs: Vec<u64>,
    bytes: u64,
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
