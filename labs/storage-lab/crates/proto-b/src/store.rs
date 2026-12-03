//! The state of an open store and its core: staging, sealing, reading, the
//! head and the log.
//!
//! - New objects go to a staging pack in RAM. A full one is sealed: it becomes
//!   one blob. A barrier seals all of them.
//! - Lock order: `head`, `seal`, `core`. Only `core` is held for lookups. No
//!   blob, ref or log call is made under `core`.

use crate::contract::{BlobId, PACK, Range, Stores};
use crate::gc::Gc;
use crate::head::HeadValue;
use crate::index::Index;
use crate::logrec::{self, Record};
use crate::pack::{self, Found, HEADER, Loc, MAX_ENTRIES};
use lab_facade::{Epoch, ErrorKind, Lsn, ObjId, Result, StoreError, Version};
use std::collections::{BTreeMap, HashSet};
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
    /// The GC that runs.
    pub gc: Option<Gc>,
}

impl Core {
    /// Pins an object in the GC that runs.
    pub fn pin(&mut self, id: &ObjId) -> Result<()> {
        match &mut self.gc {
            Some(gc) => gc.pins.add(id),
            None => Ok(()),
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
    /// Packs that are doomed and whose blobs can still be there.
    pub doomed: Mutex<Vec<BlobId>>,
    pub gate: Gate,
    /// A sync failed, so what it did not save is lost for good.
    broken: AtomicBool,
    pub tickets: AtomicU64,
}

/// What a read found.
pub enum Got<'a> {
    Missing,
    /// The stored bytes are wrong.
    Bad,
    Good(&'a [u8]),
}

fn err(kind: ErrorKind, op: &'static str, what: &'static str) -> StoreError {
    StoreError::with(kind, op, what)
}

impl Store {
    pub fn new(s: Stores, sizes: Sizes, writer: bool, me: [u8; 16]) -> Self {
        let index = Index::new(&s.scratch, sizes.index_entries);
        Store {
            s,
            sizes,
            writer,
            epoch: Epoch(0),
            me,
            core: Mutex::new(Core {
                index,
                bufs: BTreeMap::new(),
                open: None,
                packs: BTreeMap::new(),
                next_seq: 0,
                gc: None,
            }),
            // Blobs of an earlier session can have no barrier yet.
            seal: Mutex::new(true),
            head: Mutex::default(),
            log: Mutex::new(None),
            doomed: Mutex::default(),
            gate: Gate::default(),
            broken: AtomicBool::new(false),
            tickets: AtomicU64::new(0),
        }
    }

    pub fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap()
    }

    // ---- open ----

    /// Opens as Writer or as Reader.
    pub fn open(&mut self) -> Result<()> {
        if self.writer {
            self.take_epoch()?;
            // From here on no older writer of this host adds to the log.
            self.s.scratch.clean()?;
            self.s.scratch.claim()?;
            let from = self.head.get_mut().unwrap().value.log_from;
            if from > 0 {
                // A crash can have taken records that the head covers. Then
                // the log must not give their positions again.
                self.s.log.drop_before(self.epoch, Lsn(from))?;
            }
            self.s.blobs.abort_older(self.epoch)?;
            let mut end = self.log.lock().unwrap();
            *end = Some(self.read_log_end()?);
            drop(end);
        } else if let Some((v, _)) = self.read_head()? {
            self.epoch = Epoch(v.epoch);
            self.head.get_mut().unwrap().value = v;
        }
        let doomed = self.head.get_mut().unwrap().value.doomed.clone();
        self.load(&doomed, false)?;
        if self.writer && !doomed.is_empty() {
            *self.doomed.get_mut().unwrap() = doomed;
            self.delete_doomed()?;
        }
        Ok(())
    }

    /// Starts a new epoch.
    fn take_epoch(&mut self) -> Result<()> {
        let mut tries = 0;
        loop {
            let (mut value, ver) = match self.read_head()? {
                Some((v, ver)) => (v, Some(ver)),
                None => (HeadValue::default(), None),
            };
            if value.writer != self.me || ver.is_none() {
                value.epoch += 1;
                value.writer = self.me;
                let ep = Epoch(value.epoch);
                match self.s.refs.cas(ep, ver.as_ref(), &value.encode()) {
                    Ok(_) => {}
                    // Read again: another writer opened, or the answer was
                    // lost.
                    Err(e) if e.kind == ErrorKind::CasConflict && tries < TRIES => {}
                    Err(e) if e.kind == ErrorKind::Ambiguous && tries < 1 => {}
                    Err(e) => return Err(e),
                }
                tries += 1;
                continue;
            }
            if u32::try_from(value.epoch).is_err() {
                return Err(err(ErrorKind::Unsupported, "open", "no epoch is left"));
            }
            self.epoch = Epoch(value.epoch);
            *self.head.get_mut().unwrap() = HeadCache {
                value,
                ver,
                known: true,
            };
            return self.s.refs.barrier(self.epoch);
        }
    }

    /// Adds the packs of the store that it does not know to the index, but not
    /// the ones of this epoch. With `adopt` an object that is there stays where
    /// it is.
    pub fn load(&self, doomed: &[BlobId], adopt: bool) -> Result<()> {
        let doomed: HashSet<BlobId> = doomed.iter().copied().collect();
        let mut cut = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = self.s.blobs.list(after.as_deref())?;
            for (id, len) in page.items {
                let mine = self.writer && u64::from(id.epoch) >= self.epoch.0;
                if mine || doomed.contains(&id) || self.core().packs.contains_key(&id) {
                    continue;
                }
                match pack::table(&*self.s.blobs, id, len)? {
                    Found::Missing => {}
                    Found::Cut => cut.push(id),
                    Found::Table(t) => {
                        let mut core = self.core();
                        core.index.room()?;
                        for (oid, loc) in t {
                            if !adopt || core.index.get(&oid)?.is_none() {
                                core.index.set(&oid, Some(loc));
                            }
                        }
                        core.packs.insert(id, len);
                    }
                }
            }
            match page.next {
                Some(t) => after = Some(t),
                None => break,
            }
        }
        if self.writer && !cut.is_empty() {
            // Nobody can use them. They only cost space.
            let _ = self.s.blobs.delete_many(self.epoch, &cut);
        }
        Ok(())
    }

    /// A Reader reads the head. When it is a new one, the Reader also looks
    /// for new packs.
    pub fn follow(&self) -> Result<Option<(HeadValue, Version)>> {
        let now = self.read_head()?;
        if let Some((v, _)) = &now
            && !self.writer
        {
            let mut h = self.head.lock().unwrap();
            if h.value != *v {
                self.load(&v.doomed, false)?;
                h.value = v.clone();
            }
        }
        Ok(now)
    }

    /// The Writer moved objects, so the packs of this Reader are old. It reads
    /// the new ones. A location in a pack that is gone is hidden by the one in
    /// the new pack.
    fn refresh(&self) -> Result<()> {
        let doomed = self.read_head()?.map_or(Vec::new(), |(v, _)| v.doomed);
        self.load(&doomed, false)
    }

    // ---- checks ----

    /// An error when this session can change nothing.
    pub fn can_write(&self, op: &'static str) -> Result<()> {
        if !self.writer {
            return Err(err(ErrorKind::Unsupported, op, "a Reader changes nothing"));
        }
        if self.broken.load(Ordering::SeqCst) {
            return Err(err(ErrorKind::Io, op, "a sync of this session failed"));
        }
        Ok(())
    }

    /// CasConflict when another writer opened the store.
    pub fn fence(&self, op: &'static str) -> Result<()> {
        match self.read_head()? {
            Some((v, _)) if v.writer == self.me => Ok(()),
            _ => Err(err(ErrorKind::CasConflict, op, "there is a newer writer")),
        }
    }

    /// Notes a failed sync. Transient and TimedOut changed nothing.
    pub fn synced(&self, r: Result<()>) -> Result<()> {
        if let Err(e) = &r
            && e.kind == ErrorKind::Io
        {
            self.broken.store(true, Ordering::SeqCst);
        }
        r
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
                    };
                }
                _ => return Err(err(ErrorKind::CasConflict, op, "there is a newer writer")),
            }
        }
        Ok(h)
    }

    /// Writes a new head value, durable. Once the value can be seen, a failed
    /// barrier gives Ambiguous.
    pub fn swap_head(&self, h: &mut HeadCache, mut new: HeadValue) -> Result<()> {
        new.doomed = self.doomed.lock().unwrap().clone();
        let bytes = new.encode();
        match self.s.refs.cas(self.epoch, h.ver.as_ref(), &bytes) {
            Ok(v) => h.ver = Some(v),
            Err(e) if e.kind == ErrorKind::Ambiguous => {
                h.known = false;
                match self.s.refs.get() {
                    Ok(Some((b, v))) if b == bytes => h.ver = Some(v),
                    _ => return Err(e),
                }
            }
            Err(e) => {
                h.known &= e.kind != ErrorKind::CasConflict;
                return Err(e);
            }
        }
        h.value = new;
        h.known = true;
        self.synced(self.s.refs.barrier(self.epoch))
            .map_err(|e| match e.kind {
                ErrorKind::Crashed => e,
                _ => StoreError::with(ErrorKind::Ambiguous, "head barrier", e),
            })
    }

    // ---- log ----

    fn read_log_end(&self) -> Result<u64> {
        let mut end = 0;
        self.s.log.read(Lsn(0), &mut |l, rec| {
            logrec::decode(rec)?;
            end = l.0 + 1;
            Ok(true)
        })?;
        Ok(end)
    }

    pub fn log_append(&self, rec: &[u8]) -> Result<Lsn> {
        let bytes = logrec::encode(self.epoch.0, rec)?;
        let mut end = self.log.lock().unwrap();
        if !self.s.scratch.claimed()? {
            let op = "log_append";
            return Err(err(ErrorKind::CasConflict, op, "there is a newer writer"));
        }
        match self.s.log.append(self.epoch, &bytes) {
            Ok(l) => {
                *end = end.map(|e| e.max(l.0 + 1));
                Ok(l)
            }
            Err(e) => {
                if matches!(e.kind, ErrorKind::Ambiguous | ErrorKind::Io) {
                    *end = None;
                }
                Err(e)
            }
        }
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
        self.synced(self.s.log.barrier(self.epoch))
    }

    /// Gives the records from a position on. A cut record was never synced. A
    /// record of an older writer after one of a newer writer came too late.
    pub fn read_log(&self, from: u64, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>) -> Result<()> {
        let mut newest = 0;
        self.s.log.read(Lsn(from), &mut |l, rec| {
            if let Record::Whole(epoch, data) = logrec::decode(rec)?
                && epoch >= newest
            {
                newest = epoch;
                f(l, data)?;
            }
            Ok(true)
        })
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
            if self.core().find(id, true)?.is_none() {
                new.push(i);
            }
        }
        let mut full = false;
        for i in new {
            let (form, stored) = pack::encode(items[i]);
            let mut core = self.core();
            if core.find(&out[i], true)?.is_none() {
                core.pin(&out[i])?;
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
        self.seal_locked(&mut changed, all)
    }

    fn seal_locked(&self, changed: &mut bool, all: bool) -> Result<()> {
        let ids = self.core().to_seal(all);
        for id in ids {
            let Some(data) = self.core().freeze(id) else {
                continue;
            };
            *changed = true;
            let mut r = self.s.blobs.put(self.epoch, id, &data);
            if r.as_ref().is_err_and(|e| e.kind == ErrorKind::Ambiguous) {
                r = self.s.blobs.put(self.epoch, id, &data);
            }
            match r {
                Ok(()) => {}
                // The key is of this session only, so an earlier try worked.
                Err(e) if e.kind == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let mut core = self.core();
            core.bufs.remove(&id);
            core.packs.insert(id, data.len() as u64);
        }
        Ok(())
    }

    /// Every object so far is durable after this.
    pub fn barrier(&self) -> Result<()> {
        let mut changed = self.seal.lock().unwrap();
        self.seal_locked(&mut changed, true)?;
        if *changed {
            self.synced(self.s.blobs.barrier(self.epoch))?;
            *changed = false;
        }
        Ok(())
    }

    /// A blob came by another way than a seal.
    pub fn note_blob(&self, id: BlobId, len: u64) {
        *self.seal.lock().unwrap() = true;
        self.core().packs.insert(id, len);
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
        self.s.blobs.delete_many(self.epoch, &ids)?;
        self.synced(self.s.blobs.barrier(self.epoch))?;
        {
            let mut core = self.core();
            ids.iter().for_each(|id| {
                core.packs.remove(id);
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
        for _ in 0..TRIES {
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
                drop(core);
                for i in missing {
                    f(i, Got::Missing)?;
                }
                for (i, loc, rec) in staged {
                    give(check.then_some(&ids[i]), i, &loc, Some(&rec), f)?;
                }
                self.read_sealed(ids, sealed, check, &mut lost, f)?;
            }
            if lost.is_empty() {
                return Ok(());
            }
            // A GC moved these objects. Their new place is in the index.
            if !self.writer {
                self.refresh()?;
            }
            todo = lost;
        }
        if self.writer {
            return Err(err(ErrorKind::Corrupt, "get", "a pack is missing"));
        }
        // No new pack has them, so the Writer removed them.
        todo.into_iter().try_for_each(|i| f(i, Got::Missing))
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
        self.s.blobs.read_ranges(&ranges, &mut |k, data| {
            for (i, loc) in &groups[k] {
                let Some(data) = data else {
                    lost.push(*i);
                    continue;
                };
                let at = (u64::from(loc.off) - ranges[k].off) as usize;
                let rec = data.get(at..at + loc.len as usize);
                give(check.then_some(&ids[*i]), *i, loc, rec, f)?;
            }
            Ok(())
        })
    }
}

fn give(
    id: Option<&ObjId>,
    i: usize,
    loc: &Loc,
    rec: Option<&[u8]>,
    f: &mut dyn FnMut(usize, Got<'_>) -> Result<()>,
) -> Result<()> {
    let data = rec.and_then(|r| pack::unpack(loc, r));
    match data.filter(|d| id.is_none_or(|id| ObjId::of(d) == *id)) {
        Some(d) => f(i, Got::Good(&d)),
        None => f(i, Got::Bad),
    }
}
