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
}

fn err(kind: ErrorKind, op: &'static str, what: &'static str) -> StoreError {
    StoreError::with(kind, op, what)
}

impl Core {
    fn gc(&mut self, t: GcTicket, op: &'static str) -> Result<&mut Gc> {
        let gc = self.gc.as_mut().filter(|gc| gc.ticket == t);
        gc.ok_or_else(|| err(ErrorKind::NotFound, op, "no such GC"))
    }
}

impl Store {
    pub fn gc_begin(&self) -> Result<GcTicket> {
        let ticket = GcTicket(1 + self.tickets.fetch_add(1, Ordering::SeqCst));
        let gc = Gc {
            ticket,
            live: RunWriter::new(&self.s.scratch, 33)?,
            last: None,
            done: None,
            pins: IdSet::new(&self.s.scratch, self.sizes.pin_entries),
        };
        // From here on every call pins what it uses. A call that started
        // before did not pin all, so it must end first.
        self.core().gc = Some(gc);
        self.gate.wait_older();
        Ok(ticket)
    }

    pub fn gc_feed(&self, t: GcTicket, ids: &[ObjId]) -> Result<()> {
        let op = "gc_feed";
        let mut core = self.core();
        let gc = core.gc(t, op)?;
        if gc.done.is_some() {
            return Err(err(ErrorKind::Unsupported, op, "the live set is complete"));
        }
        let first = gc.last.iter().chain(ids);
        if !first.is_sorted() {
            return Err(err(ErrorKind::Unsupported, op, "the ids go down"));
        }
        for id in ids {
            if gc.last != Some(*id) {
                gc.live.push(&id.0)?;
                gc.last = Some(*id);
            }
        }
        Ok(())
    }

    pub fn gc_finish(&self, t: GcTicket) -> Result<GcReport> {
        let op = "gc_finish";
        let live = self.live_set(t, op)?;
        // What was put before can be dead, so it must be in a pack.
        self.seal(true)?;
        let doomed = self.doomed.lock().unwrap().clone();
        self.load(&doomed, true)?;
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
            let empty = merge && small(len);
            if self.sweep(t, &live, (id, len), empty, &mut report)? {
                old.push(id);
            }
            if old.len() >= DOOM {
                self.remove(&mut old)?;
            }
        }
        self.remove(&mut old)?;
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
        let table = match pack::table(&*self.s.blobs, id, len)? {
            Found::Table(table) => table,
            Found::Cut | Found::Missing => {
                return Err(err(ErrorKind::Corrupt, "gc_finish", "a pack is missing"));
            }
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
                if *is_live || core.gc(t, "gc_finish")?.pins.has(oid)? {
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
                return Ok(false);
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
        self.barrier()?;
        {
            let mut h = self.lock_head("gc_finish")?;
            let before = self.doomed.lock().unwrap().clone();
            self.doomed.lock().unwrap().extend(old.iter());
            let new = h.value.clone();
            if let Err(e) = self.swap_head(&mut h, new) {
                // The names must not stay in the list: with no durable head,
                // the blobs may not go.
                *self.doomed.lock().unwrap() = before;
                return Err(e);
            }
        }
        old.clear();
        self.delete_doomed()
    }
}
