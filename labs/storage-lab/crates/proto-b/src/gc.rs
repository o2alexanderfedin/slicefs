//! The garbage collection.
//!
//! - The live set comes as ascending ids and goes to a sorted run in scratch
//!   (R7). The sweep compares the table of each pack with it.
//! - An object is dead when it is not in the live set and not pinned. The
//!   check and the removal from the index are one step under the lock of the
//!   core. A put finds and pins an object under the same lock. So a put either
//!   keeps the object or stores it again.
//! - A pack with a dead or an old record is emptied: its live records go to
//!   the staging pack. When these are durable, the number of the old pack goes
//!   into the head (one compare and swap). Only then its blob is removed.
//! - Many small packs are emptied too, so that they become few.
//! - The sweep needs no list of the blobs. A list is used only to find packs
//!   that an older writer sent too late. A pack that the list does not show
//!   stays until a later GC. A pack that it shows two times is known by then.

use crate::contract::BlobId;
use crate::pack::{self, Found, Loc};
use crate::run::{IdSet, Run, RunWriter};
use crate::store::{Core, Got, Store};
use lab_facade::{ErrorKind, GcReport, GcTicket, ObjId, Result, StoreError, names};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// The bytes of one copy step.
const COPY: usize = 1 << 20;
/// The old packs that wait for one change of the head.
const DOOM: usize = 64;
/// With more small packs than this, a GC merges them. Each commit makes one.
const SMALL_PACKS: usize = 16;

/// The state of a GC.
pub struct Gc {
    ticket: GcTicket,
    live: RunWriter,
    last: Option<ObjId>,
    /// Set when the live set is complete.
    done: Option<Arc<Run>>,
    pub pins: IdSet,
    /// Pins of puts that a commit ended while this GC runs.
    pub held: Vec<IdSet>,
    /// The rounds of pins that this GC keeps.
    pub hold_below: u64,
    /// The last id before a `gc_feed` that failed. It can come again.
    again: Option<Option<ObjId>>,
}

fn err(kind: ErrorKind, op: &'static str, what: &'static str) -> StoreError {
    StoreError::with(kind, op, what)
}

impl Core {
    fn gc(&mut self, t: GcTicket, op: &'static str) -> Result<&mut Gc> {
        let gc = self.gc.as_mut().filter(|gc| gc.ticket == t);
        gc.ok_or_else(|| err(ErrorKind::NotFound, op, "no such GC"))
    }

    /// True when a GC must keep this object, also when no live set has it.
    fn pinned(&mut self, t: GcTicket, id: &ObjId) -> Result<bool> {
        if self.pins.has(id)? {
            return Ok(true);
        }
        let gc = self.gc(t, "gc_finish")?;
        for set in gc.held.iter().chain([&gc.pins]) {
            if set.has(id)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Store {
    pub fn gc_begin(&self) -> Result<GcTicket> {
        let ticket = GcTicket(1 + self.tickets.fetch_add(1, Ordering::SeqCst));
        let mut gc = Gc {
            ticket,
            live: RunWriter::new(&self.s.scratch, 33)?,
            last: None,
            done: None,
            pins: IdSet::new(&self.s.scratch, self.sizes.pin_entries),
            held: Vec::new(),
            hold_below: 0,
            again: None,
        };
        // From here on every call pins what it uses. A call that started
        // before did not pin all, so it must end first.
        {
            let mut core = self.core();
            // Puts that a commit covers while this GC runs stay pinned.
            gc.hold_below = core.pins.hold();
            core.gc = Some(gc);
        }
        self.gate.wait_older();
        // The caller walks its tree now, so each pack must be known.
        self.heal()?;
        let v = self.lock_head("gc_begin")?.value.clone();
        self.load(&self.core, &v, true)?;
        // Uploads that this session could not drop. They only cost space.
        let sending = |seq: u32| self.core().sending.contains(&seq);
        let _ = self.s.blobs.abort_older(self.epoch, &sending);
        Ok(ticket)
    }

    pub fn gc_feed(&self, t: GcTicket, ids: &[ObjId]) -> Result<()> {
        let op = "gc_feed";
        let mut core = self.core();
        let gc = core.gc(t, op)?;
        if gc.done.is_some() {
            return Err(err(ErrorKind::Unsupported, op, "the live set is complete"));
        }
        let before = gc.again.unwrap_or(gc.last);
        if !before.iter().chain(ids).is_sorted() {
            return Err(err(ErrorKind::Unsupported, op, "the ids go down"));
        }
        for id in ids {
            if gc.last.is_none_or(|l| l < *id) {
                if let Err(e) = gc.live.push(&id.0) {
                    gc.again = Some(before);
                    return Err(e);
                }
                gc.last = Some(*id);
            }
        }
        gc.again = None;
        Ok(())
    }

    pub fn gc_finish(&self, t: GcTicket) -> Result<GcReport> {
        let op = "gc_finish";
        let live = self.live_set(t, op)?;
        // What was put before can be dead, so it must be in a pack.
        self.seal(true)?;
        let doomed = self.doomed.lock().unwrap().clone();
        let packs: Vec<(BlobId, u64)> = {
            let core = self.core();
            let packs = core.packs.iter().map(|(id, len)| (*id, *len));
            packs.filter(|(id, _)| !doomed.contains(id)).collect()
        };
        let mut report = GcReport::default();
        let mut old = Vec::new();
        let small = |len: u64| len < self.sizes.pack_bytes as u64 / 4;
        let merge = packs.iter().filter(|(_, len)| small(*len)).count() > SMALL_PACKS;
        for (id, len) in packs {
            let suspect = self.core().suspect.contains(&id);
            let empty = suspect || (merge && small(len));
            if self.sweep(t, &live, (id, len), empty, &mut report)? {
                old.push(id);
            }
            if old.len() >= DOOM {
                self.remove(&mut old)?;
            }
        }
        // When each live object is in a good pack, nobody needs the damaged
        // ones.
        let mut bad = BTreeMap::new();
        if !self.core().bad.is_empty() && self.all_live(&live)? {
            // From here on no read can find one of them good and use it.
            bad = std::mem::take(&mut self.core().bad);
            old.extend(bad.keys());
        }
        if let Err(e) = self.remove(&mut old) {
            // The doomed ones go, so no read may use them again.
            let doomed = self.doomed.lock().unwrap().clone();
            bad.retain(|id, _| !doomed.contains(id));
            self.core().bad.append(&mut bad);
            return Err(e);
        }
        // Packs of an earlier try.
        self.delete_doomed()?;
        let mut core = self.core();
        core.gc(t, op)?;
        core.gc = None;
        Ok(report)
    }

    fn live_set(&self, t: GcTicket, op: &'static str) -> Result<Arc<Run>> {
        let mut core = self.core();
        let gc = core.gc(t, op)?;
        if let Some(run) = &gc.done {
            return Ok(run.clone());
        }
        gc.live.finish()?;
        // The writer has ended, so an empty one takes its place.
        let empty = RunWriter::new(&self.s.scratch, 33)?;
        let run = Arc::new(std::mem::replace(&mut gc.live, empty).done());
        gc.done = Some(run.clone());
        Ok(run)
    }

    fn all_live(&self, live: &Run) -> Result<bool> {
        let mut after: Option<ObjId> = None;
        loop {
            let part = live.after(after.as_ref(), 256)?;
            for rec in &part {
                let id = ObjId(std::array::from_fn(|k| rec[k]));
                if self.core().index.get(&id)?.is_none() {
                    return Ok(false);
                }
                after = Some(id);
            }
            if part.is_empty() {
                return Ok(true);
            }
        }
    }

    /// Sweeps one pack. With `empty` its live records move in any case. True
    /// when nothing in the pack counts any more.
    fn sweep(
        &self,
        t: GcTicket,
        live: &Run,
        (id, len): (BlobId, u64),
        empty: bool,
        report: &mut GcReport,
    ) -> Result<bool> {
        let table = match pack::table(&*self.s.blobs, id, len) {
            Ok(Found::Table(table)) => table,
            // A damaged pack stays, and the rest of the GC goes on.
            Ok(Found::Cut | Found::Missing) => {
                self.fence("gc_finish")?;
                return Ok(false);
            }
            Err(e) if e.kind == ErrorKind::Corrupt => return Ok(false),
            Err(e) => return Err(e),
        };
        let mut is_live = Vec::with_capacity(table.len());
        for (oid, _) in &table {
            is_live.push(live.get(oid)?.is_some());
        }
        let mut keep: Vec<(ObjId, Loc)> = Vec::new();
        for (part, is_live) in table.chunks(256).zip(is_live.chunks(256)) {
            let mut core = self.core();
            core.index.room()?;
            for ((oid, loc), is_live) in part.iter().zip(is_live) {
                if core.index.get(oid)? != Some(*loc) {
                    // Another copy of the object counts, or none.
                    continue;
                }
                core.gc(t, "gc_finish")?;
                if *is_live || core.pinned(t, oid)? {
                    keep.push((*oid, *loc));
                } else {
                    core.index.set(oid, None);
                    report.removed_objects += 1;
                    report.removed_bytes += u64::from(loc.len);
                }
            }
        }
        if keep.len() == table.len() && !empty {
            return Ok(false);
        }
        keep.sort_by_key(|(_, l)| l.off);
        let mut rest = &keep[..];
        while !rest.is_empty() {
            let mut n = 0;
            let mut bytes = 0;
            while n < rest.len() && (n == 0 || bytes < COPY) {
                bytes += rest[n].1.len as usize;
                n += 1;
            }
            let (now, later) = rest.split_at(n);
            if !self.copy(now, report)? {
                // A record is wrong. The pack stays, so nothing else is lost.
                return Ok(false);
            }
            rest = later;
        }
        Ok(true)
    }

    /// Copies what counts of a pack to the staging pack. A wrong record stays.
    pub fn save_pack(&self, table: Vec<(ObjId, Loc)>) -> Result<()> {
        let mut report = GcReport::default();
        let mut rest = &table[..];
        while !rest.is_empty() {
            let mut now = Vec::new();
            let mut bytes = 0;
            let mut core = self.core();
            while let Some((rec, more)) = rest.split_first()
                && bytes < COPY
            {
                rest = more;
                if core.index.get(&rec.0)? == Some(rec.1) {
                    bytes += rec.1.len as usize;
                    now.push(*rec);
                }
            }
            core.index.room()?;
            drop(core);
            if !self.copy(&now, &mut report)? {
                for rec in &now {
                    self.copy(&[*rec], &mut report)?;
                }
            }
        }
        Ok(())
    }

    /// Copies records to the staging pack. False when one of them is wrong.
    fn copy(&self, recs: &[(ObjId, Loc)], report: &mut GcReport) -> Result<bool> {
        let ids: Vec<ObjId> = recs.iter().map(|r| r.0).collect();
        // The hash is checked here, so a wrong byte is never copied.
        let mut data: Vec<Option<Vec<u8>>> = vec![None; ids.len()];
        for _ in 0..2 {
            self.read(&ids, false, true, &mut |i, got| {
                if let Got::Good(d) = got {
                    data[i] = Some(d.to_vec());
                }
                Ok(())
            })?;
            if data.iter().all(Option::is_some) {
                break;
            }
        }
        for ((oid, loc), data) in recs.iter().zip(data) {
            let Some(data) = data else {
                // A put or a GC can have made this one old.
                match self.core().index.get(oid)? == Some(*loc) {
                    true => return Ok(false),
                    false => continue,
                }
            };
            let (form, stored) = pack::encode(&data);
            let mut core = self.core();
            if core.index.get(oid)? == Some(*loc) {
                let form = (form, data.len());
                core.stage(self.epoch, self.sizes.pack_bytes, oid, form, &stored);
                report.copied_bytes += stored.len() as u64;
                (self.s.count)(names::GC_COPY_BYTES, stored.len() as u64);
            }
        }
        self.room()?;
        Ok(true)
    }

    /// Removes old packs. The copies are durable first, then the head names
    /// the packs, then the blobs go.
    fn remove(&self, old: &mut Vec<BlobId>) -> Result<()> {
        if old.is_empty() {
            return Ok(());
        }
        let synced = self.barrier()?;
        let mut h = self.lock_head("gc_finish")?;
        let mut new = h.value.clone();
        self.mark(&mut new, &synced);
        self.doom(&mut h, new, old)?;
        drop(h);
        self.marked(&synced);
        old.clear();
        self.delete_doomed()
    }
}
