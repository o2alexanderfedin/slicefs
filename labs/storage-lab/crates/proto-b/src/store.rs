//! The state of an open store and its core: staging, sealing, reading, the
//! head and the log.
//!
//! - New objects go to a staging pack in RAM. A full one is sealed: it becomes
//!   one blob. A barrier seals all of them.
//! - Lock order: `head`, `seal`, `core`. Only `core` is held for lookups. No
//!   blob, ref or log call is made under `core`.
//! - After a failed sync the session changes nothing more. Each sync, each
//!   change of the head and each removal looks at that again, under the lock
//!   that the failed call held.
//! - A failed sync leaves a note that other sessions see. Each sync looks for
//!   new notes before it counts. A session that finds one changes nothing more.
//! - A pack that an earlier session left with no sync that is known is
//!   suspect: it can be read, but it gives no dedup hit. A barrier or a GC
//!   writes its objects again.
//! - A damaged pack is set aside. While there is one, no object is said not to
//!   exist.
//! - A Reader says that an object does not exist only after it loaded the
//!   newest head. When a pack of it is gone, it loads all packs again.

use crate::contract::{BlobId, PACK, Range, Scratch, Stores};
use crate::gc::Gc;
use crate::head::HeadValue;
use crate::index::Index;
use crate::logrec::{self, Filter, Kind, Rec};
use crate::pack::{self, Found, HEADER, Loc, MAX_ENTRIES};
use crate::pins::Pins;
use lab_facade::{Epoch, ErrorKind, HeadRecord, Lsn, ObjId, Result, StoreError, Version};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

/// The sizes of a store. They are host policy; the limits of the backend come
/// from its `info`.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    /// The most bytes of a staging pack.
    pub pack_bytes: usize,
    /// The most index entries in RAM.
    pub index_entries: usize,
    /// The most pinned ids in RAM.
    pub pin_entries: usize,
    /// The bytes of an upload part.
    pub part_bytes: usize,
    /// The bytes after which a stream starts a new pack.
    pub stream_pack_bytes: usize,
    /// A longer stream is an upload. A shorter one goes to the staging pack.
    pub small_stream: u64,
}

impl Default for Sizes {
    fn default() -> Self {
        Sizes {
            pack_bytes: 4 << 20,
            index_entries: 64 << 10,
            pin_entries: 64 << 10,
            part_bytes: 8 << 20,
            stream_pack_bytes: 64 << 20,
            small_stream: 256 << 10,
        }
    }
}

/// The most items of a batch.
pub const MAX_ITEMS: usize = 1024;
/// The most bytes of one object and of one put.
pub const MAX_BYTES: usize = 4 << 20;
/// One read step holds about this many bytes.
const READ_GROUP: usize = 4 << 20;
/// Records with a smaller hole between them are read as one range.
const HOLE: u64 = 16 << 10;
/// A range over more than one record has this many bytes at most.
const MAX_RANGE: u64 = 1 << 20;
/// How often a lookup is done again when a pack is gone.
const TRIES: u32 = 8;
/// How often a call is made again when the server could not decide.
pub const AGAIN: u32 = 4;

/// A staging pack.
pub struct Buf {
    /// The header, the records and, when it is frozen, the rest of the pack.
    data: Arc<Vec<u8>>,
    entries: Vec<(ObjId, Loc)>,
    frozen: bool,
}

/// What changes together.
pub struct Core {
    pub index: Index,
    /// The staging packs that are not sealed yet.
    bufs: BTreeMap<BlobId, Buf>,
    /// The one that gets new objects.
    open: Option<BlobId>,
    /// The sealed packs and their lengths.
    pub packs: BTreeMap<BlobId, u64>,
    next_seq: u32,
    /// The packs of streams that are not stored yet.
    pub sending: BTreeSet<u32>,
    /// Packs whose `put` or upload has an end that nobody knows.
    pub unsure: BTreeSet<u32>,
    /// See the top of this file.
    pub suspect: BTreeSet<BlobId>,
    /// The suspect ones whose objects no barrier wrote again yet.
    unsaved: BTreeMap<BlobId, u64>,
    /// Packs of earlier sessions that are durable, with no mark in the head.
    unmarked: BTreeSet<BlobId>,
    /// Damaged packs and their lengths.
    pub bad: BTreeMap<BlobId, u64>,
    /// What puts and streams used since the last commit.
    pub pins: Pins,
    /// The GC that runs.
    pub gc: Option<Gc>,
}

impl Core {
    fn new(scratch: &Arc<dyn Scratch>, sizes: &Sizes) -> Self {
        Core {
            index: Index::new(scratch, sizes.index_entries),
            bufs: BTreeMap::new(),
            open: None,
            packs: BTreeMap::new(),
            next_seq: 0,
            sending: BTreeSet::new(),
            unsure: BTreeSet::new(),
            suspect: BTreeSet::new(),
            unsaved: BTreeMap::new(),
            unmarked: BTreeSet::new(),
            bad: BTreeMap::new(),
            pins: Pins::new(scratch, sizes.pin_entries),
            gc: None,
        }
    }

    /// Pins an object in the GC that runs.
    pub fn pin(&mut self, id: &ObjId) -> Result<()> {
        match &mut self.gc {
            Some(gc) => gc.pins.add(id),
            None => Ok(()),
        }
    }

    /// Pins what a put or a stream uses, until a commit.
    pub fn pin_put(&mut self, id: &ObjId) -> Result<()> {
        self.pin(id)?;
        self.pins.add(id)
    }

    /// A location that a put can use.
    pub fn sound(&self, id: &ObjId) -> Result<Option<Loc>> {
        let found = self.index.get(id)?;
        Ok(found.filter(|l| !self.suspect.contains(&l.pack)))
    }

    /// A dedup hit, pinned until a commit.
    pub fn hit(&mut self, id: &ObjId) -> Result<bool> {
        let found = self.sound(id)?.is_some();
        if found {
            self.pin_put(id)?;
        }
        Ok(found)
    }

    /// A commit gave Ok. The GC that runs keeps what was pinned at its start.
    fn end_commit(&mut self, cut: u64) {
        let ended = self.pins.end_commit(cut);
        if let Some(gc) = &mut self.gc {
            let held = ended.into_iter().filter(|(r, _)| *r < gc.hold_below);
            gc.held.extend(held.map(|(_, set)| set));
        }
    }

    /// The location of an object, pinned.
    pub fn find(&mut self, id: &ObjId, pin: bool) -> Result<Option<Loc>> {
        let found = self.index.get(id)?;
        if found.is_some() && pin {
            self.pin(id)?;
        }
        Ok(found)
    }

    /// A number for a new pack.
    pub fn new_pack(&mut self, ep: Epoch) -> BlobId {
        let seq = self.next_seq;
        self.next_seq += 1;
        BlobId {
            kind: PACK,
            epoch: ep.0 as u32,
            seq,
        }
    }

    /// Adds a record to the staging pack and to the index.
    pub fn stage(
        &mut self,
        ep: Epoch,
        max: usize,
        id: &ObjId,
        (form, raw): (u8, usize),
        stored: &[u8],
    ) {
        let full = |b: &Buf| {
            b.frozen
                || b.entries.len() >= MAX_ENTRIES
                || (!b.entries.is_empty() && b.data.len() + stored.len() > max)
        };
        let open = self
            .open
            .filter(|id| self.bufs.get(id).is_some_and(|b| !full(b)));
        let pack = match open {
            Some(pack) => pack,
            None => self.new_pack(ep),
        };
        self.open = Some(pack);
        let buf = self.bufs.entry(pack).or_insert_with(|| Buf {
            data: Arc::new(pack::header(0).to_vec()),
            entries: Vec::new(),
            frozen: false,
        });
        let loc = Loc {
            pack,
            off: buf.data.len() as u32,
            len: stored.len() as u32,
            raw: raw as u32,
            form,
        };
        // A frozen pack gets no record, so nobody else has this one.
        Arc::make_mut(&mut buf.data).extend_from_slice(stored);
        buf.entries.push((*id, loc));
        self.index.set(id, Some(loc));
    }

    /// The stored bytes of a record that is not sealed yet.
    fn staged(&self, loc: &Loc) -> Option<Vec<u8>> {
        let buf = self.bufs.get(&loc.pack)?;
        let bytes = buf.data.get(loc.off as usize..loc.end() as usize)?;
        Some(bytes.to_vec())
    }

    /// The staging packs that a seal takes: all, or only the full ones.
    fn to_seal(&self, all: bool) -> Vec<BlobId> {
        let ids = self.bufs.keys().copied();
        ids.filter(|id| all || Some(*id) != self.open).collect()
    }

    /// The bytes of the whole pack.
    fn freeze(&mut self, id: BlobId) -> Option<Arc<Vec<u8>>> {
        if self.open == Some(id) {
            self.open = None;
        }
        let buf = self.bufs.get_mut(&id)?;
        if !buf.frozen {
            let data = Arc::make_mut(&mut buf.data);
            let at = data.len() as u64;
            pack::finish(data, at, &mut buf.entries);
            let len = data.len() as u64;
            data[..HEADER].copy_from_slice(&pack::header(len));
            buf.frozen = true;
        }
        Some(buf.data.clone())
    }
}

/// The head as this session last wrote or read it.
#[derive(Default)]
pub struct HeadCache {
    pub value: HeadValue,
    ver: Option<Version>,
    /// False after a change whose end is unknown.
    known: bool,
    /// The value can be seen, but a sync of it did not end well.
    dirty: bool,
}

/// Counts the calls that run, so that a GC can wait for the older ones.
#[derive(Default)]
pub struct Gate {
    m: Mutex<(u64, BTreeMap<u64, usize>)>,
    cv: Condvar,
}

pub struct InCall<'a>(&'a Gate, u64);

impl Gate {
    pub fn enter(&self) -> InCall<'_> {
        let mut m = self.m.lock().unwrap();
        let round = m.0;
        *m.1.entry(round).or_default() += 1;
        InCall(self, round)
    }

    /// Waits until the calls that started before have ended.
    pub fn wait_older(&self) {
        let mut m = self.m.lock().unwrap();
        m.0 += 1;
        let now = m.0;
        while m.1.keys().next().is_some_and(|round| *round < now) {
            m = self.cv.wait(m).unwrap();
        }
    }
}

impl Drop for InCall<'_> {
    fn drop(&mut self) {
        let mut m = self.0.m.lock().unwrap();
        if let Some(n) = m.1.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.1.remove(&self.1);
            }
        }
        self.0.cv.notify_all();
    }
}

/// A put or a stream that runs.
pub struct InWrite<'a>(&'a Store, u64);

impl Drop for InWrite<'_> {
    fn drop(&mut self) {
        self.0.core().pins.leave(self.1);
    }
}

/// An open store.
pub struct Store {
    pub s: Stores,
    pub sizes: Sizes,
    /// False in a Reader session.
    pub writer: bool,
    pub epoch: Epoch,
    me: [u8; 16],
    pub core: Mutex<Core>,
    /// One seal at a time. True: a blob changed since the last barrier.
    seal: Mutex<bool>,
    pub head: Mutex<HeadCache>,
    /// The end of the log, or `None` when it must be read again.
    log: Mutex<Option<u64>>,
    /// One sync of the log at a time.
    log_sync: Mutex<()>,
    /// The name of the log of this host.
    log_id: [u8; 16],
    /// Packs that are doomed and whose blobs can still be there.
    pub doomed: Mutex<Vec<BlobId>>,
    pub gate: Gate,
    /// A sync failed, so what it did not save is lost for good.
    broken: AtomicBool,
    /// The last range of packs that a barrier of this session saved.
    saved: Mutex<(u32, u32)>,
    /// The sync that failed was one of another session.
    lost_by_other: AtomicBool,
    /// The notes of failed syncs at the open.
    losses: Option<Version>,
    /// One writer of suspect packs at a time.
    saving: Mutex<()>,
    pub tickets: AtomicU64,
}

/// What a barrier made durable, for the head.
pub struct Synced {
    /// Ranges of packs of this session.
    own: Vec<(u32, u32)>,
    /// Packs of earlier ones.
    older: Vec<BlobId>,
}

/// What a read found.
pub enum Got<'a> {
    Missing,
    /// It is not found, but a damaged pack can have it.
    Unknown,
    /// The stored bytes are wrong.
    Bad,
    Good(&'a [u8]),
}

fn err(kind: ErrorKind, op: &'static str, what: &'static str) -> StoreError {
    StoreError::with(kind, op, what)
}

/// The server answered, but it did not say if a compare failed.
pub fn undecided(op: &'static str) -> StoreError {
    err(ErrorKind::Transient, op, "the server could not decide")
}

/// An open publishes nothing, so its change of the head can be made again.
fn open_kind(e: StoreError) -> StoreError {
    match e.kind {
        ErrorKind::Ambiguous => StoreError::with(ErrorKind::Transient, "open", e),
        _ => e,
    }
}

impl Store {
    pub fn new(s: Stores, sizes: Sizes, writer: bool, me: [u8; 16]) -> Self {
        let core = Core::new(&s.scratch, &sizes);
        Store {
            s,
            sizes,
            writer,
            epoch: Epoch(0),
            me,
            core: Mutex::new(core),
            // Blobs of an earlier session can have no barrier yet.
            seal: Mutex::new(true),
            head: Mutex::default(),
            log: Mutex::new(None),
            log_sync: Mutex::new(()),
            log_id: me,
            doomed: Mutex::default(),
            gate: Gate::default(),
            broken: AtomicBool::new(false),
            saved: Mutex::default(),
            lost_by_other: AtomicBool::new(false),
            losses: None,
            saving: Mutex::default(),
            tickets: AtomicU64::new(0),
        }
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap()
    }

    // ---- open ----

    /// Opens as Writer or as Reader.
    pub fn open(&mut self) -> Result<()> {
        if !self.writer {
            if let Some((v, _)) = self.reload(false)? {
                self.epoch = Epoch(v.epoch);
            }
            return Ok(());
        }
        // A damaged head or log stops the open before it stops a writer.
        self.log_name()?;
        self.losses = self.s.refs.losses()?;
        self.take_epoch()?;
        let mut value = self.head.get_mut().unwrap().value.clone();
        *self.doomed.get_mut().unwrap() = value.doomed.clone();
        self.s.scratch.start(self.epoch)?;
        let moved = self.start_log(&mut value)?;
        self.s.blobs.abort_older(self.epoch, &|_| true)?;
        let cut = self.load(&self.core, &value, false)?;
        if moved.is_some() || !cut.is_empty() {
            // Nobody can use a cut pack. Its name is durable before it goes.
            if let Some(from) = moved {
                value.cover(&self.log_id, from, self.epoch.0);
            }
            let mut h = self.lock_head("open")?;
            self.swap_raw(&mut h, value, &cut).map_err(open_kind)?;
        }
        if let Some(from) = moved {
            let _ = self.s.log.drop_before(self.epoch, Lsn(from));
        }
        // What stays is in the head, and the next GC or open removes it.
        match self.delete_doomed() {
            Err(e) if matches!(e.kind, ErrorKind::Transient | ErrorKind::TimedOut) => {}
            r => r?,
        }
        // A newer writer can have come in between.
        self.fence("open")
    }

    /// Starts a new epoch.
    fn take_epoch(&mut self) -> Result<()> {
        for _ in 0..2 * TRIES {
            let (mut value, ver) = match self.read_head()? {
                Some((v, ver)) => (v, Some(ver)),
                None => (HeadValue::default(), None),
            };
            if value.writer != self.me || ver.is_none() {
                value.epoch += 1;
                if u32::try_from(value.epoch).is_err() {
                    return Err(err(ErrorKind::Unsupported, "open", "no epoch is left"));
                }
                value.writer = self.me;
                let ep = Epoch(value.epoch);
                match self.s.refs.cas(ep, ver.as_ref(), &value.encode()) {
                    Ok(_) => {}
                    // Read again: another writer opened, or the answer was
                    // lost, or the server did not compare.
                    Err(e) if matches!(e.kind, ErrorKind::CasConflict | ErrorKind::Ambiguous) => {}
                    Err(e) => return Err(e),
                }
                continue;
            }
            self.epoch = Epoch(value.epoch);
            *self.head.get_mut().unwrap() = HeadCache {
                value,
                ver,
                known: true,
                dirty: false,
            };
            return self.ref_barrier();
        }
        Err(undecided("open"))
    }

    /// Adds the packs of the store that it does not know to the index, but not
    /// the ones of this epoch. With `adopt` an object that is there stays where
    /// it is. Gives the cut packs that no commit covers.
    pub fn load(&self, core: &Mutex<Core>, v: &HeadValue, adopt: bool) -> Result<Vec<BlobId>> {
        let core = || core.lock().unwrap();
        let skip: HashSet<BlobId> = v.doomed.iter().copied().collect();
        let mut cut = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        let mut new = false;
        loop {
            let page = self.s.blobs.list(after.as_deref())?;
            for (id, len) in page.items {
                let mine = self.writer && u64::from(id.epoch) >= self.epoch.0;
                if mine || skip.contains(&id) || core().packs.contains_key(&id) {
                    continue;
                }
                match pack::table(&*self.s.blobs, id, len) {
                    Ok(Found::Missing) => {}
                    Ok(Found::Cut) if !v.was_whole(id) => cut.push(id),
                    Ok(Found::Table(t)) => {
                        new = true;
                        self.add_pack(&mut core(), id, len, t, v, adopt)?;
                    }
                    Ok(Found::Cut) => drop(core().bad.insert(id, len)),
                    Err(e) if e.kind == ErrorKind::Corrupt => {
                        core().bad.insert(id, len);
                    }
                    Err(e) => return Err(e),
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => break,
            }
        }
        if new && self.writer {
            // They can have no sync yet.
            *self.seal.lock().unwrap() = true;
        }
        Ok(cut)
    }

    fn add_pack(
        &self,
        core: &mut Core,
        id: BlobId,
        len: u64,
        table: Vec<(ObjId, Loc)>,
        v: &HeadValue,
        adopt: bool,
    ) -> Result<()> {
        core.index.room()?;
        let (synced, safe) = (v.synced(id), self.s.blobs.info().durable_on_return);
        let suspect = self.writer && !synced && !safe;
        if suspect {
            core.suspect.insert(id);
            core.unsaved.insert(id, len);
        } else if self.writer && !synced && id.epoch >= v.floor {
            core.unmarked.insert(id);
        }
        for (oid, loc) in table {
            let keep = match core.index.get(&oid)? {
                None => false,
                // A suspect copy never hides a sound one.
                Some(l) => match (core.suspect.contains(&l.pack), suspect) {
                    (true, false) => false,
                    (false, true) => true,
                    _ => adopt,
                },
            };
            if !keep {
                core.index.set(&oid, Some(loc));
            }
        }
        core.bad.remove(&id);
        core.packs.insert(id, len);
        Ok(())
    }

    /// Reads the tables of the damaged packs again. A read can have been
    /// wrong. True when one of them is good.
    pub fn heal(&self) -> Result<bool> {
        let bad: Vec<(BlobId, u64)> = {
            let core = self.core();
            core.bad.iter().map(|(id, len)| (*id, *len)).collect()
        };
        let mut any = false;
        for (id, len) in bad {
            match pack::table(&*self.s.blobs, id, len) {
                Ok(Found::Table(t)) => {
                    let v = self.head.lock().unwrap().value.clone();
                    let mut core = self.core();
                    // A GC can have taken it.
                    if core.bad.contains_key(&id) {
                        self.add_pack(&mut core, id, len, t, &v, true)?;
                        any = true;
                    }
                }
                Ok(Found::Missing) => {
                    self.core().bad.remove(&id);
                }
                Ok(Found::Cut) => {}
                Err(e) if e.kind == ErrorKind::Corrupt => {}
                Err(e) => return Err(e),
            }
        }
        if any && self.writer {
            *self.seal.lock().unwrap() = true;
        }
        Ok(any)
    }

    /// Some lookup found nothing. True when it can find more now.
    pub fn look_again(&self) -> Result<bool> {
        if !self.writer {
            self.reload(false)?;
        }
        Ok(self.heal()? || !self.writer)
    }

    /// Some lookup found nothing. An error when that is not certain.
    pub fn sure_missing(&self, op: &'static str) -> Result<()> {
        if self.writer {
            self.fence(op)?;
        }
        match self.core().bad.is_empty() {
            true => Ok(()),
            false => Err(err(ErrorKind::Corrupt, op, "a pack is damaged")),
        }
    }

    /// The head. A Reader also looks for the packs of it.
    pub fn follow(&self) -> Result<Option<(HeadValue, Version)>> {
        if self.writer {
            self.sync_dirty_head()?;
            return self.read_head();
        }
        self.reload(false)
    }

    /// A Reader reads the head, and the new packs when the head is a new one.
    /// With `all` it reads every pack again, because one that it knew is gone:
    /// an object of it can also be in an older pack.
    ///
    /// While it loads, a GC can move objects. Then it loads once more.
    fn reload(&self, all: bool) -> Result<Option<(HeadValue, Version)>> {
        let mut h = self.head.lock().unwrap();
        let fresh = all.then(|| Mutex::new(Core::new(&self.s.scratch, &self.sizes)));
        let mut now = self.read_head()?;
        for _ in 0..TRIES {
            let Some((v, ver)) = now else {
                return Ok(None);
            };
            if !all && h.ver.as_ref() == Some(&ver) {
                return Ok(Some((v, ver)));
            }
            self.load(fresh.as_ref().unwrap_or(&self.core), &v, false)?;
            now = self.read_head()?;
            if now.as_ref().is_some_and(|(n, _)| n.moves == v.moves) {
                if let Some(fresh) = fresh {
                    *self.core() = fresh.into_inner().unwrap();
                }
                h.value = v.clone();
                h.ver = Some(ver.clone());
                return Ok(Some((v, ver)));
            }
        }
        Err(err(ErrorKind::Transient, "load", "the store changes"))
    }

    /// The last change of the head had no good sync. The caller reads the head
    /// to see what is there, so it is made durable first.
    fn sync_dirty_head(&self) -> Result<()> {
        // When a commit runs, that one syncs.
        if let Ok(mut h) = self.head.try_lock()
            && h.dirty
            && !self.broken.load(Ordering::SeqCst)
        {
            self.ref_barrier()?;
            h.dirty = false;
        }
        Ok(())
    }

    // ---- checks ----

    /// An error when this session can change nothing.
    pub fn can_write(&self, op: &'static str) -> Result<()> {
        if !self.writer {
            return Err(err(ErrorKind::Unsupported, op, "a Reader changes nothing"));
        }
        self.not_broken(op)
    }

    /// An error after a failed sync.
    fn not_broken(&self, op: &'static str) -> Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(err(ErrorKind::Io, op, "a sync failed: open again"));
        }
        Ok(())
    }

    /// A newer writer can remove packs and scratch files of this session. Then
    /// the true error is that there is a newer writer.
    pub fn mine<T>(&self, op: &'static str, r: Result<T>) -> Result<T> {
        if let Err(e) = &r
            && self.writer
            && matches!(
                e.kind,
                ErrorKind::Io | ErrorKind::Corrupt | ErrorKind::NotFound
            )
            && let Err(f) = self.fence(op)
            && f.kind == ErrorKind::CasConflict
        {
            return Err(f);
        }
        r
    }

    /// Notes a put or a stream, for the pins.
    pub fn write_call(&self) -> InWrite<'_> {
        InWrite(self, self.core().pins.enter())
    }

    /// CasConflict when another writer opened the store.
    pub fn fence(&self, op: &'static str) -> Result<()> {
        match self.read_head()? {
            Some((v, _)) if v.writer == self.me => Ok(()),
            _ => Err(err(ErrorKind::CasConflict, op, "there is a newer writer")),
        }
    }

    /// Notes a failed sync. Transient and TimedOut changed nothing.
    fn failed(&self, e: &StoreError) -> bool {
        let failed = e.kind == ErrorKind::Io;
        if failed {
            self.broken.store(true, Ordering::SeqCst);
        }
        failed
    }

    /// The sync of another session failed.
    fn lost(&self, op: &'static str) -> StoreError {
        self.lost_by_other.store(true, Ordering::SeqCst);
        self.broken.store(true, Ordering::SeqCst);
        err(ErrorKind::Io, op, "the sync of another session failed")
    }

    /// True when another open can work.
    pub fn open_again(&self) -> bool {
        self.lost_by_other.load(Ordering::SeqCst)
    }

    fn ref_barrier(&self) -> Result<()> {
        self.synced(self.s.refs.barrier(self.epoch))
    }

    fn blob_barrier(&self) -> Result<()> {
        self.synced(self.s.blobs.barrier(self.epoch))
    }

    /// The end of a sync of the blobs or of the ref. A failed one takes the
    /// changes of every session with it. So it leaves a note, and a good one
    /// counts only when there is no new note.
    fn synced(&self, r: Result<()>) -> Result<()> {
        let op = "barrier";
        if let Err(e) = &r
            && self.failed(e)
        {
            let _ = self.s.refs.note_loss(self.epoch);
        }
        r?;
        match self.s.refs.losses()? == self.losses {
            true => Ok(()),
            false => Err(self.lost(op)),
        }
    }

    /// A sync of the log. Its notes are records. `from` is a position after
    /// the records that this session looked at.
    fn log_barrier(&self, from: u64) -> Result<()> {
        if let Err(e) = self.s.log.barrier(self.epoch) {
            if self.failed(&e) {
                let _ = self.add_record(Kind::Lost, &[]);
            }
            return Err(e);
        }
        self.log_lost(from, u64::MAX)
    }

    /// An error when there is a note in this part of the log.
    fn log_lost(&self, from: u64, to: u64) -> Result<()> {
        let mut lost = false;
        self.s.log.read(Lsn(from), &mut |l, rec| {
            if l.0 < to
                && let Some(r) = logrec::decode(rec)?
            {
                lost |= r.kind == Kind::Lost;
            }
            Ok(l.0 < to && !lost)
        })?;
        match lost {
            true => Err(self.lost("log")),
            false => Ok(()),
        }
    }

    // ---- head ----

    /// The head of the store now.
    pub fn read_head(&self) -> Result<Option<(HeadValue, Version)>> {
        match self.s.refs.get()? {
            None => Ok(None),
            Some((b, ver)) => Ok(Some((HeadValue::decode(&b)?, ver))),
        }
    }

    /// Locks the head and makes sure that it is known.
    pub fn lock_head(&self, op: &'static str) -> Result<MutexGuard<'_, HeadCache>> {
        let mut h = self.head.lock().unwrap();
        if !h.known {
            match self.read_head()? {
                Some((value, ver)) if value.writer == self.me => {
                    *h = HeadCache {
                        value,
                        ver: Some(ver),
                        known: true,
                        dirty: h.dirty,
                    };
                }
                _ => return Err(err(ErrorKind::CasConflict, op, "there is a newer writer")),
            }
        }
        Ok(h)
    }

    /// Writes a new head value, durable. Once the value can be seen, a failed
    /// barrier gives Ambiguous.
    fn swap_head(&self, h: &mut HeadCache, new: HeadValue) -> Result<()> {
        self.doom(h, new, &[])
    }

    /// Dooms packs, with [`Store::swap_head`].
    pub fn doom(&self, h: &mut HeadCache, new: HeadValue, old: &[BlobId]) -> Result<()> {
        let r = self.swap_raw(h, new, old);
        r.map_err(|e| match h.dirty {
            true if e.kind != ErrorKind::Crashed => {
                StoreError::with(ErrorKind::Ambiguous, "head barrier", e)
            }
            _ => e,
        })
    }

    /// The same, with the kind of the failed barrier. Then `dirty` is true.
    /// `more` gets into the list of doomed packs when it is durable. Nobody
    /// may remove a pack before.
    fn swap_raw(&self, h: &mut HeadCache, mut new: HeadValue, more: &[BlobId]) -> Result<()> {
        self.not_broken("head")?;
        new.doomed = self.doomed.lock().unwrap().clone();
        new.doomed.extend(more);
        new.moves += u64::from(!more.is_empty());
        let was = std::mem::take(&mut h.dirty);
        if let Err(e) = self.cas_head(h, &new.encode()) {
            h.dirty = was;
            return Err(e);
        }
        h.value = new;
        h.known = true;
        h.dirty = true;
        self.ref_barrier()?;
        h.dirty = false;
        self.doomed.lock().unwrap().extend(more);
        Ok(())
    }

    /// The compare and swap. A conflict is one only when the value changed.
    fn cas_head(&self, h: &mut HeadCache, bytes: &[u8]) -> Result<()> {
        let op = "head";
        let mut lost: Option<StoreError> = None;
        for _ in 0..AGAIN {
            let e = match self.s.refs.cas(self.epoch, h.ver.as_ref(), bytes) {
                Ok(v) => {
                    h.ver = Some(v);
                    return Ok(());
                }
                Err(e) => e,
            };
            match e.kind {
                ErrorKind::Ambiguous => lost = Some(e),
                ErrorKind::CasConflict => {}
                _ => {
                    h.known &= lost.is_none();
                    return Err(lost.unwrap_or(e));
                }
            }
            match self.s.refs.get() {
                Ok(Some((b, v))) if b == bytes => {
                    h.ver = Some(v);
                    return Ok(());
                }
                // A late change of this session, with no new published head.
                Ok(Some((b, v))) if self.own_late(h, &b) => h.ver = Some(v),
                // Nothing changed.
                Ok(now) if now.as_ref().map(|n| &n.1) == h.ver.as_ref() => {}
                Ok(_) => {
                    // With a lost answer, the value can have been there.
                    h.known = false;
                    return Err(
                        lost.unwrap_or_else(|| err(ErrorKind::CasConflict, op, "the head changed"))
                    );
                }
                Err(e) => {
                    h.known = false;
                    return Err(match lost {
                        Some(lost) => lost,
                        None => StoreError::with(ErrorKind::Transient, op, e),
                    });
                }
            }
        }
        h.known &= lost.is_none();
        Err(lost.unwrap_or_else(|| undecided(op)))
    }

    /// True when this session wrote the value for the same published head.
    fn own_late(&self, h: &HeadCache, bytes: &[u8]) -> bool {
        HeadValue::decode(bytes)
            .is_ok_and(|v| v.writer == self.me && v.version() == h.value.version())
    }

    // ---- log ----

    /// Reads the whole log: its name and its end. An empty log gets a new
    /// name: no head can cover what is not there.
    fn log_name(&mut self) -> Result<u64> {
        let (mut end, mut newest, mut id) = (0, 0, self.me);
        self.s.log.read(Lsn(0), &mut |l, rec| {
            if let Some(r) = logrec::decode(rec)?
                && r.epoch >= newest
            {
                (newest, id) = (r.epoch, r.log);
            }
            end = l.0 + 1;
            Ok(true)
        })?;
        self.log_id = id;
        Ok(end)
    }

    fn read_log_end(&self) -> Result<u64> {
        let mut end = 0;
        self.s.log.read(Lsn(0), &mut |l, _| {
            end = l.0 + 1;
            Ok(true)
        })?;
        Ok(end)
    }

    /// Adds a record of this session.
    fn add_record(&self, kind: Kind, data: &[u8]) -> Result<Lsn> {
        let bytes = logrec::encode(&Rec {
            epoch: self.epoch.0,
            kind,
            log: self.log_id,
            synced: *self.saved.lock().unwrap(),
            data,
        })?;
        self.s.log.append(self.epoch, &bytes)
    }

    /// Puts a fence into the log. From there on a record of an older writer
    /// does not count. The records that no head covers are written again and
    /// synced. Gives the position of the fence when there are such records:
    /// the head must name it.
    fn start_log(&mut self, value: &mut HeadValue) -> Result<Option<u64>> {
        let v = &value.clone();
        // An older writer can have named the log by now.
        let end = self.log_name()?;
        let from = v.log(&self.log_id).from;
        if end < from {
            // A crash took records that the head covers. The log must not give
            // their positions again.
            self.s.log.drop_before(self.epoch, Lsn(from))?;
        }
        let fence = self.add_record(Kind::Fence, &[])?.0;
        let mut end = fence + 1;
        let mut filter = Filter::default();
        let mut any = false;
        self.s.log.read(Lsn(0), &mut |l, rec| {
            if l.0 >= fence {
                return Ok(false);
            }
            let Some(r) = logrec::decode(rec)? else {
                return Ok(true);
            };
            value.mark(r.epoch as u32, r.synced);
            if filter.counts(v, l.0, &r) {
                end = self.add_record(Kind::Copy, r.data)?.0 + 1;
                any = true;
            }
            Ok(true)
        })?;
        if any {
            self.log_barrier(fence)?;
        }
        *self.log.get_mut().unwrap() = Some(end);
        Ok(any.then_some(fence))
    }

    pub fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        let op = "log_append";
        let mut end = self.log.lock().unwrap();
        self.fence(op)?;
        let want = match *end {
            Some(e) => e,
            None => self.read_log_end()?,
        };
        // Until the position is known.
        *end = None;
        match self.add_record(Kind::Data, rec) {
            Ok(l) => {
                if l.0 != want {
                    self.not_late(want, l.0)?;
                }
                *end = Some(l.0 + 1);
                Ok(l)
            }
            Err(e) => {
                if !matches!(e.kind, ErrorKind::Ambiguous | ErrorKind::Io) {
                    *end = Some(want);
                }
                Err(e)
            }
        }
    }

    /// Somebody else added records just before the record `at` of this
    /// session. When one of them is the fence of a newer writer, the record
    /// does not count. With no fence before it, a newer writer replays it.
    fn not_late(&self, from: u64, at: u64) -> Result<()> {
        let op = "log_append";
        let (mut first, mut newer, mut seen) = (None, false, false);
        let read = self.s.log.read(Lsn(from), &mut |l, rec| {
            first.get_or_insert(l.0);
            seen |= l.0 == at;
            if l.0 < at
                && let Some(r) = logrec::decode(rec)?
            {
                newer |= r.epoch > self.epoch.0;
                // The next call that makes something durable gives an error.
                if r.kind == Kind::Lost {
                    self.lost(op);
                }
            }
            Ok(l.0 < at)
        });
        if newer {
            return Err(err(ErrorKind::CasConflict, op, "there is a newer writer"));
        }
        if read.is_err() || !seen || first != Some(from) {
            // A newer writer dropped a part, so nobody can say.
            return Err(err(ErrorKind::Ambiguous, op, "there is a newer writer"));
        }
        Ok(())
    }

    /// The position after the last record.
    pub fn log_end(&self) -> Result<u64> {
        let mut end = self.log.lock().unwrap();
        match *end {
            Some(e) => Ok(e),
            None => {
                let e = self.read_log_end()?;
                *end = Some(e);
                Ok(e)
            }
        }
    }

    pub fn fsync(&self) -> Result<()> {
        let _one = self.log_sync.lock().unwrap();
        // Between the records of this session `log_append` looked.
        let end = self.log_end()?;
        self.not_broken("fsync")?;
        self.log_barrier(end)
    }

    /// Gives the records that no head covers. A writer that opens or commits
    /// beside it can drop records that it did not see. Before that the head
    /// changes what it covers, so that is looked at last.
    pub fn read_log(&self, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        let head = || -> Result<HeadValue> {
            Ok(self.read_head()?.map_or(HeadValue::default(), |(v, _)| v))
        };
        let v = head()?;
        let mut filter = Filter::default();
        let mut logs: BTreeSet<[u8; 16]> = BTreeSet::new();
        self.s.log.read(Lsn(0), &mut |l, rec| {
            if let Some(r) = logrec::decode(rec)? {
                logs.insert(r.log);
                if filter.counts(&v, l.0, &r) {
                    f(l, r.data)?;
                }
            }
            Ok(true)
        })?;
        let now = head()?;
        match logs.iter().all(|id| now.log(id) == v.log(id)) {
            true => Ok(()),
            false => Err(err(ErrorKind::Transient, "replay", "the log changed")),
        }
    }

    // ---- commit ----

    /// Publishes a head.
    pub fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        let op = "commit";
        let cut = self.core().pins.begin_commit();
        // Before the lock of the head, because it reads objects.
        self.save_suspect(op)?;
        let covered = self.log_end()?;
        let mut h = self.lock_head(op)?;
        let now = h.value.head.as_ref().map(|_| h.value.version());
        if now.as_ref() != expected {
            return Err(err(ErrorKind::CasConflict, op, "the version is old"));
        }
        // With nothing to seal, the compare and swap alone is the check.
        if self.has_staged() {
            self.fence(op)?;
        }
        let synced = self.barrier()?;
        let mut new = h.value.clone();
        new.commits += 1;
        self.mark(&mut new, &synced);
        new.cover(&self.log_id, covered, self.epoch.0);
        new.head = Some(head.clone());
        self.swap_head(&mut h, new)?;
        let version = h.value.version();
        drop(h);
        self.core().end_commit(cut);
        self.marked(&synced);
        // The last covered record stays: it has the name of the log. When the
        // drop fails, the next commit does it.
        let upto = Lsn(covered.saturating_sub(1));
        let _ = self.s.log.drop_before(self.epoch, upto);
        Ok(version)
    }

    // ---- write ----

    /// Makes room before a batch: seals full staging packs and moves a full
    /// index map to scratch. After an error nothing changed.
    pub fn room(&self) -> Result<()> {
        let mut core = self.core();
        core.index.room()?;
        let full = !core.to_seal(false).is_empty();
        drop(core);
        match full {
            true => self.seal(false),
            false => Ok(()),
        }
    }

    /// Stores objects. Gives an id per item.
    pub fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        self.room()?;
        out.extend(items.iter().map(|d| ObjId::of(d)));
        // The compression runs with no lock.
        let mut new = Vec::new();
        for (i, id) in out.iter().enumerate() {
            if !self.core().hit(id)? {
                new.push(i);
            }
        }
        let mut full = false;
        for i in new {
            let (form, stored) = pack::encode(items[i]);
            let mut core = self.core();
            if !core.hit(&out[i])? {
                core.pin_put(&out[i])?;
                let form = (form, items[i].len());
                core.stage(self.epoch, self.sizes.pack_bytes, &out[i], form, &stored);
                full = !core.to_seal(false).is_empty();
            }
        }
        match full {
            true => self.seal(false),
            false => Ok(()),
        }
    }

    /// Makes blobs of the staging packs: of all, or of the full ones.
    pub fn seal(&self, all: bool) -> Result<()> {
        let mut changed = self.seal.lock().unwrap();
        self.seal_locked(&mut changed, all).map(drop)
    }

    /// Gives the packs that are stored then. A stream that runs, or whose end
    /// nobody knows, is not a part of them.
    fn seal_locked(&self, changed: &mut bool, all: bool) -> Result<Synced> {
        self.not_broken("seal")?;
        let (ids, synced) = {
            let core = self.core();
            let mut own = Vec::new();
            let mut from = 0;
            for seq in core.sending.union(&core.unsure) {
                own.push((from, *seq));
                from = seq + 1;
            }
            own.push((from, core.next_seq));
            let older = core.unmarked.iter().copied().collect();
            (core.to_seal(all), Synced { own, older })
        };
        for id in ids {
            let Some(data) = self.core().freeze(id) else {
                continue;
            };
            *changed = true;
            self.put_pack(id, &data)?;
            let mut core = self.core();
            core.bufs.remove(&id);
            core.packs.insert(id, data.len() as u64);
        }
        Ok(synced)
    }

    /// The packs of a barrier go into the head. With [`Store::marked`] they
    /// are done.
    pub fn mark(&self, v: &mut HeadValue, synced: &Synced) {
        for range in &synced.own {
            v.mark(self.epoch.0 as u32, *range);
        }
        for id in &synced.older {
            v.mark(id.epoch, (id.seq, id.seq + 1));
        }
    }

    pub fn marked(&self, synced: &Synced) {
        let mut core = self.core();
        for id in &synced.older {
            core.unmarked.remove(id);
        }
    }

    /// Puts a pack. Only this session uses the key, so a pack that is there is
    /// one of an earlier try.
    fn put_pack(&self, id: BlobId, data: &[u8]) -> Result<()> {
        let op = "put";
        let mut last = None;
        for _ in 0..AGAIN {
            match self.s.blobs.put(self.epoch, id, data) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind == ErrorKind::Ambiguous => last = Some(e),
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                // A server can also say this and not mean it.
                Err(e) if e.kind == ErrorKind::AlreadyExists => {
                    if self.stored(id, data.len() as u64)? {
                        return Ok(());
                    }
                }
                Err(e) => return Err(e),
            }
            self.fence(op)?;
        }
        Err(last.unwrap_or_else(|| undecided(op)))
    }

    /// True when the pack is there.
    pub fn stored(&self, id: BlobId, len: u64) -> Result<bool> {
        let mut lens = Vec::new();
        self.s.blobs.lens(&[id], &mut lens)?;
        Ok(lens == [Some(len)])
    }

    /// Writes the objects of suspect packs to staging packs. A failed sync can
    /// have lost the packs, and a caller that sees the objects can count on
    /// them. The old packs go at the next GC.
    pub fn save_suspect(&self, op: &'static str) -> Result<()> {
        let _one = self.saving.lock().unwrap();
        if self.core().unsaved.is_empty() {
            return Ok(());
        }
        self.can_write(op)?;
        self.fence(op)?;
        loop {
            let Some((id, len)) = self.core().unsaved.first_key_value().map(|(i, l)| (*i, *l))
            else {
                return Ok(());
            };
            match pack::table(&*self.s.blobs, id, len) {
                Ok(Found::Table(table)) => self.save_pack(table)?,
                // Its objects give Corrupt.
                Ok(_) => {}
                Err(e) if e.kind == ErrorKind::Corrupt => {}
                Err(e) => return Err(e),
            }
            self.core().unsaved.remove(&id);
        }
    }

    /// Every object so far is durable after this, but for the ones that
    /// [`Store::save_suspect`] did not write.
    pub fn barrier(&self) -> Result<Synced> {
        let mut changed = self.seal.lock().unwrap();
        let synced = self.seal_locked(&mut changed, true)?;
        if *changed {
            self.blob_barrier()?;
            *changed = false;
        }
        if let Some(last) = synced.own.last() {
            *self.saved.lock().unwrap() = *last;
        }
        Ok(synced)
    }

    /// A pack came by another way than a seal. The pack and its objects become
    /// known in one step: for a GC a pack with no objects has no use.
    pub fn note_blob(&self, id: BlobId, len: u64, entries: &[(ObjId, Loc)]) -> Result<()> {
        let mut changed = self.seal.lock().unwrap();
        *changed = true;
        let mut core = self.core();
        // After an error it has no objects that count, and a GC removes it.
        core.sending.remove(&id.seq);
        core.packs.insert(id, len);
        let mut new = Vec::with_capacity(entries.len());
        for (oid, _) in entries {
            new.push(core.sound(oid)?.is_none());
            core.pin_put(oid)?;
        }
        for ((oid, loc), _) in entries.iter().zip(new).filter(|(_, new)| *new) {
            core.index.set(oid, Some(*loc));
        }
        Ok(())
    }

    /// True when a barrier has something to seal.
    pub fn has_staged(&self) -> bool {
        !self.core().bufs.is_empty()
    }

    /// Removes the blobs of the doomed packs. Their names are in the durable
    /// head. They leave the list when their removal is durable.
    pub fn delete_doomed(&self) -> Result<()> {
        let ids = self.doomed.lock().unwrap().clone();
        if ids.is_empty() {
            return Ok(());
        }
        self.not_broken("delete")?;
        self.s.blobs.delete_many(self.epoch, &ids)?;
        {
            // A sync that fails must stop the one that waits for it.
            let _one = self.seal.lock().unwrap();
            self.not_broken("delete")?;
            self.blob_barrier()?;
        }
        {
            let mut core = self.core();
            ids.iter().for_each(|id| {
                core.packs.remove(id);
                core.suspect.remove(id);
                core.unsaved.remove(id);
                core.unmarked.remove(id);
                core.bad.remove(id);
            });
        }
        self.doomed.lock().unwrap().retain(|id| !ids.contains(id));
        Ok(())
    }

    // ---- read ----

    /// Reads objects. `f` gets each index once. With no `check` the bytes can
    /// be wrong, and the caller checks them.
    pub fn read(
        &self,
        ids: &[ObjId],
        pin: bool,
        check: bool,
        f: &mut dyn FnMut(usize, Got<'_>) -> Result<()>,
    ) -> Result<()> {
        let mut todo: Vec<usize> = (0..ids.len()).collect();
        // A Reader has the newest head.
        let mut newest = self.writer;
        for tries in 0..TRIES {
            let mut lost = Vec::new();
            let mut rest = &todo[..];
            while !rest.is_empty() {
                let mut missing = Vec::new();
                let mut staged = Vec::new();
                let mut sealed = Vec::new();
                let mut bytes = 0;
                let mut core = self.core();
                while let Some((i, more)) = rest.split_first()
                    && bytes < READ_GROUP
                {
                    rest = more;
                    match core.find(&ids[*i], pin)? {
                        None => missing.push(*i),
                        Some(loc) => {
                            bytes += loc.len as usize + loc.raw as usize;
                            match core.staged(&loc) {
                                Some(rec) => staged.push((*i, loc, rec)),
                                None => sealed.push((*i, loc)),
                            }
                        }
                    }
                }
                let bad = !core.bad.is_empty();
                drop(core);
                if !missing.is_empty() {
                    if !newest || (bad && self.heal()?) {
                        lost.append(&mut missing);
                    } else if self.writer {
                        self.fence("get")?;
                    }
                }
                for i in missing {
                    f(i, if bad { Got::Unknown } else { Got::Missing })?;
                }
                for (i, loc, rec) in staged {
                    match good(check.then_some(&ids[i]), &loc, Some(&rec)) {
                        Some(d) => f(i, Got::Good(&d))?,
                        None => f(i, Got::Bad)?,
                    }
                }
                self.read_sealed(ids, sealed, check, &mut lost, f)?;
            }
            if lost.is_empty() {
                return Ok(());
            }
            // A GC moved these objects. Their new place is in the index.
            if !self.writer {
                self.reload(tries > 0)?;
                newest = true;
            }
            todo = lost;
        }
        if self.writer {
            self.fence("get")?;
            return Err(err(ErrorKind::Corrupt, "get", "a pack is missing"));
        }
        Err(err(ErrorKind::Transient, "get", "the store changes"))
    }

    /// Reads records of blobs. The ones whose blob is gone go to `lost`.
    fn read_sealed(
        &self,
        ids: &[ObjId],
        mut recs: Vec<(usize, Loc)>,
        check: bool,
        lost: &mut Vec<usize>,
        f: &mut dyn FnMut(usize, Got<'_>) -> Result<()>,
    ) -> Result<()> {
        recs.sort_by_key(|(_, l)| (l.pack, l.off));
        // Each range, and the records of it.
        let mut ranges: Vec<Range> = Vec::new();
        let mut groups: Vec<Vec<(usize, Loc)>> = Vec::new();
        for (i, loc) in recs {
            let (off, end) = (u64::from(loc.off), u64::from(loc.end()));
            if let (Some(r), Some(group)) = (ranges.last_mut(), groups.last_mut())
                && r.id == loc.pack
                && off <= r.off + r.len as u64 + HOLE
                && end - r.off <= MAX_RANGE
            {
                r.len = r.len.max((end - r.off) as usize);
                group.push((i, loc));
                continue;
            }
            ranges.push(Range {
                id: loc.pack,
                off,
                len: loc.len as usize,
            });
            groups.push(vec![(i, loc)]);
        }
        if ranges.is_empty() {
            return Ok(());
        }
        let mut wrong = Vec::new();
        self.s.blobs.read_ranges(&ranges, &mut |k, data| {
            for (i, loc) in &groups[k] {
                let Some(data) = data else {
                    lost.push(*i);
                    continue;
                };
                let at = (u64::from(loc.off) - ranges[k].off) as usize;
                let rec = data.get(at..at + loc.len as usize);
                match good(check.then_some(&ids[*i]), loc, rec) {
                    Some(d) => f(*i, Got::Good(&d))?,
                    None => wrong.push((*i, *loc)),
                }
            }
            Ok(())
        })?;
        // One wrong read does not make an object wrong.
        for (i, loc) in wrong {
            let one = Range {
                id: loc.pack,
                off: u64::from(loc.off),
                len: loc.len as usize,
            };
            self.s.blobs.read_ranges(&[one], &mut |_, data| {
                let Some(d) = data else {
                    lost.push(i);
                    return Ok(());
                };
                match good(check.then_some(&ids[i]), &loc, Some(d)) {
                    Some(d) => f(i, Got::Good(&d)),
                    None => f(i, Got::Bad),
                }
            })?;
        }
        Ok(())
    }
}

/// The right bytes of an object, or `None`.
fn good(id: Option<&ObjId>, loc: &Loc, rec: Option<&[u8]>) -> Option<Vec<u8>> {
    let data = rec.and_then(|r| pack::unpack(loc, r))?;
    id.is_none_or(|id| ObjId::of(&data) == *id).then_some(data)
}
