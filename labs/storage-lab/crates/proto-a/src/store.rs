//! The store over a [`FileStore`]: packs, index, head, write log. It has no
//! code for one backend.

use crate::files::{FileKey, FileStore, Ns, ReadReq, epoch_of, list_all};
use crate::gc::{Gate, GcBox};
use crate::index::{Index, Run, all_of};
use crate::journal::{Journal, Tail};
use crate::pack::{self, MAX_OBJECT};
use crate::root::{Head, Root, Seen};
use crate::sorted::{ENTRY, ID, Loc, Sorted, Writer, encode_all, entry, from_place, parse, place};
use lab_facade::{ErrorKind, HeadRecord, Meter, ObjId, Page, Result, StoreError, Version, World};
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// The most items and bytes of one batch.
pub const BATCH_ITEMS: usize = 1024;
pub const BATCH_BYTES: usize = 4 << 20;
/// The most entries of one pack: this bounds the RAM of the index.
const PACK_ENTRIES: usize = 32 * 1024;
/// How often an object is looked up again when its bytes are not right.
const READS: usize = 3;
/// How often a Reader loads the index again for one look.
const RELOADS: usize = 20;
/// How often an open looks again when a file went away under it.
const LOADS: usize = 5;
/// The bytes of one write when an open copies a pack.
const COPY: usize = 4 << 20;

fn err<T>(kind: ErrorKind, op: &'static str) -> Result<T> {
    Err(StoreError::new(kind, op))
}

/// The pack that takes appends.
struct Active {
    num: u64,
    len: u64,
    entries: Vec<[u8; ENTRY]>,
    /// The seal has begun: no append is possible.
    sealing: bool,
}

struct RootState {
    /// For a Reader: what its index is for.
    seen: Seen,
    /// The end of a publish is not known: read the head first.
    unknown: bool,
}

pub struct Store {
    pub world: Arc<dyn World>,
    pub fs: Arc<dyn FileStore>,
    pub writer: bool,
    pub epoch: u64,
    head: Head,
    root: Mutex<RootState>,
    /// One publish at a time.
    commits: Mutex<()>,
    pub index: Index,
    packs: Mutex<Option<Active>>,
    /// The sealed packs.
    pub known: Mutex<BTreeSet<u64>>,
    /// The numbers of new files: the epoch, then a count. So two sessions
    /// never make the same file.
    seq: AtomicU64,
    log: Mutex<Journal>,
    pub gate: Mutex<Gate>,
    pub gc: Mutex<GcBox>,
    /// A GC is on, so no runs are merged.
    pub gc_on: AtomicBool,
    /// The records of the last put. It has at most one batch.
    buffer: Mutex<Vec<u8>>,
}

/// A running call. Its objects survive a GC that starts beside it. The ones
/// of a writing call survive until a commit that starts after it.
pub struct Call<'a> {
    store: &'a Store,
    id: u64,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut g = self.store.gate.lock().unwrap();
        g.running.remove(&self.id);
        g.hold.writes.remove(&self.id);
    }
}

/// What an object read gave.
pub enum Got<'a> {
    Data(&'a [u8]),
    Missing,
    Bad,
}

/// A record to append: the id, the object length, and the record length.
pub struct NewRecord {
    pub id: ObjId,
    pub raw: u32,
    pub stored: u32,
}

impl Store {
    pub fn open(
        world: Arc<dyn World>,
        fs: Arc<dyn FileStore>,
        head: Head,
        writer: bool,
    ) -> Result<Store> {
        let seen = if writer {
            head.take_over()?
        } else {
            head.read()?
        };
        let epoch = seen.root.epoch;
        let store = Store {
            index: Index::new(fs.clone()),
            world,
            fs,
            writer,
            epoch,
            packs: Mutex::new(None),
            known: Mutex::default(),
            seq: AtomicU64::new(epoch << 32),
            log: Mutex::new(Journal::none()),
            head,
            root: Mutex::new(RootState {
                seen,
                unknown: false,
            }),
            commits: Mutex::new(()),
            gate: Mutex::default(),
            gc: Mutex::default(),
            gc_on: AtomicBool::new(false),
            buffer: Mutex::default(),
        };
        let ready = if writer {
            store.start()
        } else {
            store.load_for_reader()
        };
        store.mine("open", ready)?;
        Ok(store)
    }

    /// The open of a Writer. It takes away what an older session could still
    /// change, and nothing of a newer one.
    fn start(&self) -> Result<()> {
        let root = self.root_now().root;
        self.fs.clean(self.epoch)?;
        let number = || self.number();
        let log = Journal::open(&*self.fs, self.epoch, &root.covers, &number)?;
        *self.log.lock().unwrap() = log;
        let mut n = 1;
        while let Err(e) = self.load(&root) {
            if e.kind != ErrorKind::NotFound || n == LOADS {
                return Err(e);
            }
            // A file went away: an older session still removes.
            n += 1;
        }
        let known = self.packs_now();
        self.index
            .maintain(&number, self.epoch, self.last_gc(), &known)?;
        self.index.save(self.epoch, self.last_gc(), &known)?;
        self.forget_old(&root)
    }

    /// Turns an error into the right one when a newer session took over: the
    /// files of this one are gone then.
    pub fn mine<T>(&self, op: &'static str, r: Result<T>) -> Result<T> {
        match r {
            Err(e)
                if self.writer
                    && !matches!(
                        e.kind,
                        ErrorKind::CasConflict | ErrorKind::Unsupported | ErrorKind::Ambiguous
                    ) =>
            {
                match self.fence(op) {
                    Err(f) if f.kind == ErrorKind::CasConflict => Err(f),
                    _ => Err(e),
                }
            }
            r => r,
        }
    }

    pub fn meter(&self) -> &Meter {
        self.world.meter()
    }

    /// The packs that this session knows.
    pub fn packs_now(&self) -> BTreeSet<u64> {
        self.known.lock().unwrap().clone()
    }

    /// A number for a new file.
    pub fn number(&self) -> u64 {
        self.seq.fetch_add(1, Ordering::SeqCst)
    }

    /// Every file of this session from now on has at least this number.
    pub fn next_number(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    /// Makes the index from the manifest, the Idx files of the packs that it
    /// does not have, and the packs with no Idx file.
    fn load(&self, root: &Root) -> Result<()> {
        let fs = &*self.fs;
        let dead = match root.dead {
            None => None,
            Some(n) => {
                let file = Sorted::open(fs, FileKey::new(Ns::Dead, n), ENTRY)?;
                Some(file.ok_or(StoreError::new(ErrorKind::NotFound, "load"))?)
            }
        };
        let number = || self.number();
        let claim: &dyn Fn() -> u64 = &number;
        let (before, claim) = match self.writer {
            true => (self.epoch, Some(claim)),
            false => (u64::MAX, None),
        };
        let mut runs = Index::load(fs, before, root.gc, claim)?.unwrap_or_default();
        let mut known = BTreeSet::new();
        for r in &runs {
            known.extend(r.packs.iter().copied());
        }
        let mut mem = Vec::new();
        let new = self.find_new(&mut known, root.mark, dead.as_ref(), true, &mut mem)?;
        runs.splice(0..0, new);
        *self.known.lock().unwrap() = known;
        self.index.set(mem.into_iter().collect(), runs, dead);
        if self.writer {
            self.index.own_runs(&number)?;
        }
        Ok(())
    }

    /// Loads, so that the index is the one of a head that is still there.
    fn load_for_reader(&self) -> Result<()> {
        let mut seen = self.head.read()?;
        for _ in 0..RELOADS {
            let done = self.load(&seen.root);
            let now = self.head.read()?;
            let same = now.at == seen.at;
            match done {
                Ok(()) if same => {
                    self.root.lock().unwrap().seen = now;
                    return Ok(());
                }
                Err(e) if same && e.kind != ErrorKind::NotFound => return Err(e),
                _ => seen = now,
            }
        }
        err(ErrorKind::Transient, "open")
    }

    /// True when the index of a Reader is the one of the newest head. Else it
    /// loads it.
    fn fresh(&self) -> Result<bool> {
        let now = self.head.read()?;
        if now.at == self.root.lock().unwrap().seen.at {
            return Ok(true);
        }
        self.load_for_reader()?;
        Ok(false)
    }

    /// "Missing" and "Bad" of a Writer are only certain when no newer one
    /// took over.
    fn certain(&self) -> Result<()> {
        if self.writer {
            return self.fence("read");
        }
        Ok(())
    }

    /// Finds packs that are not in `known` and gives their runs. A list that
    /// leaves names out only leaves them for later. `own`: packs of this
    /// session too.
    fn find_new(
        &self,
        known: &mut BTreeSet<u64>,
        mark: Option<(u64, u64)>,
        dead: Option<&Sorted>,
        own: bool,
        mem: &mut Vec<(ObjId, Loc)>,
    ) -> Result<Vec<Arc<Run>>> {
        let fs = &*self.fs;
        let idx = list_all(fs, Ns::Idx)?;
        let packs: BTreeSet<u64> = list_all(fs, Ns::Pack)?.into_iter().collect();
        let mut all: BTreeSet<u64> = idx.iter().copied().collect();
        all.extend(&packs);
        let mut runs = Vec::new();
        for num in all {
            let late = self.writer && (epoch_of(num) > self.epoch);
            let skip = self.writer && !own && epoch_of(num) == self.epoch;
            if late || skip || known.contains(&num) {
                continue;
            }
            let pack = FileKey::new(Ns::Pack, num);
            let key = FileKey::new(Ns::Idx, num);
            let safe = mark.filter(|(p, _)| *p == num).map_or(0, |(_, len)| len);
            if !packs.contains(&num) && fs.len(pack)?.is_none() {
                // The pack is gone for good: its Idx file came too late.
                if self.writer {
                    fs.remove(&[key])?;
                }
                continue;
            }
            let file = match self.sealed_idx(key) {
                Ok(Some(f)) => Some(f),
                Ok(None) => None,
                // The Idx file is damaged, and the pack has the same entries.
                Err(e) if e.kind == ErrorKind::Corrupt => {
                    runs.extend(self.read_pack(num, u64::MAX, dead, mem)?);
                    known.insert(num);
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(file) = file {
                let raw = dead.is_some();
                let packs = vec![num];
                runs.push(Arc::new(Run { file, packs, raw }));
                known.insert(num);
            } else if self.writer && fs.info(Ns::Pack).local {
                let old = self.dead_of(num, dead)?;
                if !old.is_empty() {
                    // It was sealed once, so each byte of it counts.
                    runs.extend(self.read_pack(num, u64::MAX, dead, mem)?);
                    known.insert(num);
                } else if let Some((to, run)) = self.write_again(num, safe)? {
                    runs.push(Arc::new(run));
                    known.insert(to);
                }
            } else {
                runs.extend(self.read_pack(num, safe, dead, mem)?);
                known.insert(num);
            }
        }
        runs.reverse();
        Ok(runs)
    }

    /// The Idx file of a pack that the manifest does not have. A failed sync
    /// can have lost its name, so a Writer writes it again. Its bytes were
    /// synced before it had its name.
    fn sealed_idx(&self, key: FileKey) -> Result<Option<Sorted>> {
        let fs = &*self.fs;
        let file = Sorted::open(fs, key, ENTRY)?;
        if let Some(file) = &file
            && self.writer
            && fs.info(Ns::Idx).local
        {
            let d = encode_all(key, ENTRY, &all_of(fs, file)?.concat());
            fs.put_durable(key, &d)?;
        }
        Ok(file)
    }

    /// The entries of a pack that the Dead file has, by their offset.
    fn dead_of(&self, num: u64, dead: Option<&Sorted>) -> Result<Vec<(ObjId, Loc)>> {
        let mut out = Vec::new();
        let Some(dead) = dead else {
            return Ok(out);
        };
        let mut c = dead.cursor(&*self.fs, Some(&num.to_be_bytes()))?;
        while let Some(e) = c.peek().filter(|e| place(e).0 == num) {
            out.push(parse(&from_place(e)));
            c.step()?;
        }
        Ok(out)
    }

    /// Makes the entries of a pack that has no good Idx file. `safe`: so many
    /// bytes of the pack must be in records. Dead records are entries too, as
    /// in each Idx file; their bytes can be gone.
    fn read_pack(
        &self,
        num: u64,
        safe: u64,
        dead: Option<&Sorted>,
        mem: &mut Vec<(ObjId, Loc)>,
    ) -> Result<Option<Arc<Run>>> {
        let fs = &*self.fs;
        let key = FileKey::new(Ns::Pack, num);
        let mut found = Vec::new();
        let old = self.dead_of(num, dead)?;
        let skip = old.iter().map(|(_, l)| (l.off, l.stored)).collect();
        let end = pack::scan_from(fs, key, 0, &skip, &mut |off, stored, body| {
            if let Some((id, raw)) = pack::object_head(body) {
                let pack = num;
                let l = Loc {
                    pack,
                    off,
                    stored,
                    raw,
                };
                found.push((id, l));
            }
            Ok(())
        })?;
        let (Some(end), Some(len)) = (end, fs.len(key)?) else {
            return err(ErrorKind::NotFound, "pack");
        };
        if end < safe.min(len) || (safe != u64::MAX && end < safe) {
            return err(ErrorKind::Corrupt, "pack");
        }
        if !self.writer {
            mem.extend(found);
            return Ok(None);
        }
        let raw = !old.is_empty();
        found.extend(old);
        if found.is_empty() {
            return Ok(None);
        }
        let entries = found.iter().map(|(id, l)| entry(id, l)).collect();
        let mut run = self.write_idx(num, entries)?;
        run.raw = raw;
        Ok(Some(Arc::new(run)))
    }

    /// Writes the records of a pack that was not sealed to a new pack: a sync
    /// that failed can have lost them. First it takes the pack away from the
    /// sessions that could still work with it. `safe`: so many bytes of it
    /// are durable, so it stays when they are not all good.
    fn write_again(&self, num: u64, safe: u64) -> Result<Option<(u64, Run)>> {
        let fs = &*self.fs;
        if safe > 0 {
            let key = FileKey::new(Ns::Pack, num);
            match pack::scan(fs, key, &mut |_, _, _| Ok(()))? {
                None => return err(ErrorKind::NotFound, "write_again"),
                Some(end) if end < safe => return err(ErrorKind::Corrupt, "pack"),
                Some(_) => {}
            }
        }
        let from = FileKey::new(Ns::Pack, self.number());
        if !fs.rename(FileKey::new(Ns::Pack, num), from)? {
            return err(ErrorKind::NotFound, "write_again");
        }
        let to = FileKey::new(Ns::Pack, self.number());
        let mut buf = Vec::new();
        let mut len = 0;
        let mut entries = Vec::new();
        let end = pack::scan(fs, from, &mut |_, stored, body| {
            let Some((id, raw)) = pack::object_head(body) else {
                return Ok(());
            };
            let l = Loc {
                pack: to.num,
                off: len,
                stored,
                raw,
            };
            entries.push(entry(&id, &l));
            len += u64::from(stored);
            pack::frame(&[body], &mut buf);
            if buf.len() >= COPY {
                fs.append(to, &buf)?;
                buf.clear();
            }
            Ok(())
        })?;
        if end.is_none_or(|end| end < safe) {
            return err(ErrorKind::Corrupt, "pack");
        }
        if entries.is_empty() {
            fs.remove(&[from])?;
            return Ok(None);
        }
        if !buf.is_empty() {
            fs.append(to, &buf)?;
        }
        fs.seal(to)?;
        let run = self.write_idx(to.num, entries)?;
        fs.remove(&[from])?;
        Ok(Some((to.num, run)))
    }

    /// Looks for packs that the open did not see, or that an older session
    /// made after it.
    pub fn find_late_packs(&self) -> Result<()> {
        let mut known = self.packs_now();
        let before = known.clone();
        let mut mem = Vec::new();
        let dead = self.index.dead();
        let mark = self.root_now().root.mark;
        let runs = self.find_new(&mut known, mark, dead.as_ref(), false, &mut mem)?;
        self.index.adopt(runs);
        self.index.own_runs(&|| self.number())?;
        let new = known.difference(&before).copied();
        self.known.lock().unwrap().extend(new);
        Ok(())
    }

    /// Removes the runs, the manifests and the Dead files of older sessions.
    /// What this one uses of them has a new name, or is in the head.
    fn forget_old(&self, root: &Root) -> Result<()> {
        for ns in [Ns::Run, Ns::Manifest, Ns::Dead] {
            let nums = list_all(&*self.fs, ns)?.into_iter();
            let old = nums.filter(|n| epoch_of(*n) < self.epoch && Some(*n) != root.dead);
            let old: Vec<FileKey> = old.map(|n| FileKey::new(ns, n)).collect();
            self.fs.remove(&old)?;
        }
        Ok(())
    }

    /// Writes the Idx file of a pack. Gives the run of its entries.
    pub fn write_idx(&self, num: u64, mut entries: Vec<[u8; ENTRY]>) -> Result<Run> {
        entries.sort_unstable();
        entries.dedup_by(|a, b| a[..ID] == b[..ID]);
        let key = FileKey::new(Ns::Idx, num);
        let recs = entries.concat();
        let d = encode_all(key, ENTRY, &recs);
        self.fs.put_durable(key, &d)?;
        let file = if self.fs.info(Ns::Idx).local {
            Sorted::open(&*self.fs, key, ENTRY)?
        } else {
            // A lookup must not need the remote store. This copy is not
            // synced: the Idx file has the same entries.
            let mut w = Writer::new(FileKey::new(Ns::Run, self.number()), ENTRY);
            for part in recs.chunks(ENTRY * 1024) {
                w.push(&*self.fs, part)?;
            }
            Some(w.finish(&*self.fs)?)
        };
        match file {
            Some(file) => Ok(Run {
                file,
                packs: vec![num],
                raw: false,
            }),
            None => err(ErrorKind::Corrupt, "write_idx"),
        }
    }

    // ----- fence and root -----

    /// Fails for a Reader, and for a Writer that a newer one took over from.
    pub fn fence(&self, op: &'static str) -> Result<()> {
        if !self.writer {
            return err(ErrorKind::Unsupported, op);
        }
        if self.head.read()?.root.epoch != self.epoch {
            return err(ErrorKind::CasConflict, op);
        }
        Ok(())
    }

    pub fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        Ok(self.head.read()?.root.published())
    }

    /// The GC that the index is for, when no GC is between its swap and its
    /// publish.
    pub fn last_gc(&self) -> u64 {
        self.root.lock().unwrap().seen.root.gc
    }

    fn root_now(&self) -> Seen {
        self.root.lock().unwrap().seen.clone()
    }

    /// Only one publish runs at a time. Gives the root of this session. After
    /// an unknown outcome the head says what is true.
    pub fn publisher(&self, op: &'static str) -> Result<(MutexGuard<'_, ()>, Root)> {
        let one = self.commits.lock().unwrap();
        if self.root.lock().unwrap().unknown {
            let now = self.head.read()?;
            if now.root.epoch != self.epoch {
                return err(ErrorKind::CasConflict, op);
            }
            // The root can be there and not durable yet.
            self.head.sync()?;
            let mut s = self.root.lock().unwrap();
            s.seen = now;
            s.unknown = false;
        }
        Ok((one, self.root_now().root))
    }

    /// Publishes a root. The caller has the guard of `publisher`.
    pub fn publish(&self, _one: &MutexGuard<'_, ()>, next: Root) -> Result<()> {
        let old = self.root_now().at;
        let at = match self.head.swap(old.as_ref(), &next) {
            Ok(v) => v,
            Err(e) => {
                let odd = [ErrorKind::Ambiguous, ErrorKind::CasConflict].contains(&e.kind);
                self.root.lock().unwrap().unknown |= odd;
                return Err(e);
            }
        };
        self.root.lock().unwrap().seen = Seen {
            root: next,
            at: Some(at),
        };
        // Every reader sees it now, but maybe not after a crash.
        self.head.sync().map_err(|e| {
            self.root.lock().unwrap().unknown = true;
            StoreError::with(ErrorKind::Ambiguous, "head.sync", e)
        })
    }

    pub fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.fence("commit")?;
        let limit = self.hold_until()?;
        let (log, covered) = {
            let log = self.log.lock().unwrap();
            (log.log, log.next)
        };
        let (one, root) = self.publisher("commit")?;
        let now = root.published().map(|(_, v)| v);
        if now.as_ref() != expected {
            return err(ErrorKind::CasConflict, "commit");
        }
        let mark = self.barrier()?;
        let mut next = root.with_head(log, covered, head.clone());
        next.mark = next.mark.max(mark);
        let version = next.published().map(|(_, v)| v);
        self.publish(&one, next)?;
        self.release(limit);
        // The head is published. What stays behind is removed later.
        let old = self.log.lock().unwrap().drop_before(covered);
        let _ = self.fs.remove(&old);
        version.ok_or(StoreError::new(ErrorKind::Corrupt, "commit"))
    }

    // ----- packs -----

    /// Seals the active pack: its records and its Idx file are durable after
    /// this.
    fn seal_active(&self, active: &mut Option<Active>) -> Result<()> {
        let Some(a) = active else {
            return Ok(());
        };
        if a.entries.is_empty() {
            return Ok(());
        }
        a.sealing = true;
        self.fs.seal(FileKey::new(Ns::Pack, a.num))?;
        let run = self.write_idx(a.num, a.entries.clone())?;
        self.known.lock().unwrap().insert(a.num);
        self.index.sealed(a.num, run);
        *active = None;
        if !self.gc_on.load(Ordering::SeqCst) {
            let known = self.packs_now();
            self.index
                .maintain(&|| self.number(), self.epoch, self.last_gc(), &known)?;
        }
        Ok(())
    }

    /// Seals the active pack and gives the first number of later packs.
    pub fn seal_for_gc(&self) -> Result<u64> {
        let mut active = self.packs.lock().unwrap();
        self.gc_on.store(true, Ordering::SeqCst);
        self.seal_active(&mut active)?;
        *active = None;
        Ok(self.next_number())
    }

    /// Appends records and adds them to the index.
    pub fn append(&self, new: &[NewRecord], data: &[u8]) -> Result<()> {
        let mut active = self.packs.lock().unwrap();
        let full = self.fs.info(Ns::Pack).seal_bytes;
        if let Some(a) = &*active
            && (a.sealing
                || a.len + data.len() as u64 > full
                || a.entries.len() + new.len() > PACK_ENTRIES)
        {
            self.seal_active(&mut active)?;
        }
        let a = active.get_or_insert_with(|| Active {
            num: self.number(),
            len: 0,
            entries: Vec::new(),
            sealing: false,
        });
        let mut off = self.fs.append(FileKey::new(Ns::Pack, a.num), data)?;
        let mut locs = Vec::with_capacity(new.len());
        for r in new {
            let loc = Loc {
                pack: a.num,
                off,
                stored: r.stored,
                raw: r.raw,
            };
            off += u64::from(r.stored);
            a.entries.push(entry(&r.id, &loc));
            locs.push(loc);
        }
        a.len = off;
        let ids = new.iter().map(|r| r.id);
        self.index.add(ids.zip(locs));
        Ok(())
    }

    /// After Ok every object that was put before is durable. Gives the mark
    /// for the head: a pack with no Idx file yet, and its durable bytes.
    pub fn barrier(&self) -> Result<Option<(u64, u64)>> {
        let mut active = self.packs.lock().unwrap();
        if self.fs.info(Ns::Pack).barrier_seals {
            self.seal_active(&mut active)?;
            return Ok(None);
        }
        let mark = active.as_ref().map(|a| (a.num, a.len));
        drop(active);
        self.fs.barrier(Ns::Pack)?;
        Ok(mark.filter(|(_, len)| *len > 0))
    }

    // ----- objects -----

    /// Starts a call that uses these objects. `write`: what the call does is
    /// in no head yet.
    pub fn call(&self, ids: &[ObjId], write: bool) -> Result<Call<'_>> {
        let mut g = self.gate.lock().unwrap();
        g.calls += 1;
        let id = g.calls;
        if write {
            self.hold(&mut g, ids)?;
            let now = g.hold.now;
            g.hold.writes.insert(id, now);
        }
        self.note_read(&mut g, ids)?;
        g.running.insert(id, ids.to_vec());
        Ok(Call { store: self, id })
    }

    /// Runs a look in the index. A Writer can take files away from a Reader,
    /// which then loads the index again.
    fn look<T>(&self, mut f: impl FnMut() -> Result<T>) -> Result<T> {
        let mut n = 0;
        loop {
            match f() {
                Err(e)
                    if !self.writer
                        && n < RELOADS
                        && matches!(e.kind, ErrorKind::NotFound | ErrorKind::Corrupt) =>
                {
                    n += 1;
                    self.load_for_reader()?;
                }
                r => return r,
            }
        }
    }

    pub fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        self.look(|| self.index.scan(after, limit))
    }

    /// Finds objects. In a call it pins them for the GC that is on. A GC that
    /// took entries away after the look makes it look again.
    fn find(&self, call: Option<&Call<'_>>, ids: &[ObjId]) -> Result<Vec<Option<Loc>>> {
        let mut out = Vec::new();
        let mut n = 0;
        loop {
            let swaps = self.look(|| self.index.find(ids, &mut out))?;
            if !self.writer && out.contains(&None) && !self.fresh()? {
                // A Writer can have moved it.
                n += 1;
                if n > RELOADS {
                    return err(ErrorKind::Transient, "find");
                }
                continue;
            }
            if call.is_none() {
                return Ok(out);
            }
            let hits = ids.iter().zip(&out);
            let hits: Vec<_> = hits.filter_map(|(id, l)| Some((*id, (*l)?))).collect();
            let mut g = self.gate.lock().unwrap();
            if swaps == self.index.swaps() {
                self.pin_for_gc(&mut g, &hits)?;
                return Ok(out);
            }
        }
    }

    pub fn put(&self, items: &[&[u8]], out: &mut Vec<ObjId>) -> Result<()> {
        out.clear();
        let bytes: usize = items.iter().map(|d| d.len()).sum();
        let large = items.iter().any(|d| d.len() > MAX_OBJECT);
        if items.len() > BATCH_ITEMS || bytes > BATCH_BYTES || large {
            return err(ErrorKind::Unsupported, "put");
        }
        out.extend(items.iter().map(|d| ObjId::of(d)));
        // From here on a GC that starts keeps these objects.
        let call = self.call(out, true)?;
        self.fence("put")?;
        let mut first: HashMap<ObjId, &[u8]> = HashMap::new();
        let mut ids = Vec::new();
        for (id, d) in out.iter().zip(items) {
            if first.insert(*id, d).is_none() {
                ids.push(*id);
            }
        }
        let found = self.find(Some(&call), &ids)?;
        let want = ids.iter().zip(&found).filter(|(_, l)| l.is_none());
        let want = want.map(|(id, _)| first[id].len() + pack::OVERHEAD);
        // Puts of one size use the same memory again.
        let mut data = std::mem::take(&mut *self.buffer.lock().unwrap());
        data.clear();
        data.reserve(want.sum());
        let mut new = Vec::new();
        for (id, _) in ids.iter().zip(&found).filter(|(_, l)| l.is_none()) {
            let d = first[id];
            let stored = pack::object(id, d, &mut data);
            new.push(NewRecord {
                id: *id,
                raw: d.len() as u32,
                stored,
            });
        }
        if new.is_empty() {
            return Ok(());
        }
        let done = self.append(&new, &data);
        *self.buffer.lock().unwrap() = data;
        done
    }

    /// Reads objects. The sink gets each index once.
    pub fn read(
        &self,
        call: Option<&Call<'_>>,
        ids: &[ObjId],
        sink: &mut dyn FnMut(usize, Got<'_>) -> Result<()>,
    ) -> Result<()> {
        // The index of the id, the place that was read, and the tries there.
        let mut todo: Vec<(usize, Option<Loc>, usize)> =
            (0..ids.len()).map(|i| (i, None, 0)).collect();
        let mut again = false;
        while !todo.is_empty() {
            if again && !self.writer {
                // A Writer can have moved the objects.
                self.load_for_reader()?;
            }
            again = true;
            let want: Vec<ObjId> = todo.iter().map(|(i, _, _)| ids[*i]).collect();
            let found = self.find(call, &want)?;
            let mut reqs = Vec::new();
            let mut of = Vec::new();
            for (t, loc) in todo.iter_mut().zip(found) {
                let Some(l) = loc else {
                    self.certain()?;
                    sink(t.0, Got::Missing)?;
                    continue;
                };
                t.2 = if t.1 == Some(l) { t.2 + 1 } else { 1 };
                t.1 = Some(l);
                if t.2 > READS {
                    self.certain()?;
                    sink(t.0, Got::Bad)?;
                    continue;
                }
                reqs.push(ReadReq {
                    key: FileKey::new(Ns::Pack, l.pack),
                    off: l.off,
                    len: l.stored,
                });
                of.push(*t);
            }
            todo.clear();
            self.fs.read_ranges(&reqs, &mut |k, d| {
                let i = of[k].0;
                match d.and_then(|d| pack::open_object(&ids[i], d)) {
                    Some(data) => sink(i, Got::Data(&data)),
                    None => {
                        todo.push(of[k]);
                        Ok(())
                    }
                }
            })?;
        }
        Ok(())
    }

    pub fn exists(&self, ids: &[ObjId]) -> Result<Vec<bool>> {
        let found = self.find(None, ids)?;
        if found.contains(&None) {
            self.certain()?;
        }
        Ok(found.iter().map(Option::is_some).collect())
    }

    /// The length of an object, which is pinned.
    pub fn len_of(&self, id: &ObjId) -> Result<Option<u32>> {
        let call = self.call(&[*id], false)?;
        let found = self.find(Some(&call), &[*id])?;
        if found[0].is_none() {
            self.certain()?;
        }
        Ok(found[0].map(|l| l.raw))
    }

    // ----- log -----

    pub fn log_append(&self, rec: &[u8]) -> Result<lab_facade::Lsn> {
        let op = "log_append";
        let mut log = self.log.lock().unwrap();
        log.append(&*self.fs, rec, &|| self.number(), &|| self.fence(op))
    }

    pub fn replay(&self, f: &mut dyn FnMut(lab_facade::Lsn, &[u8]) -> Result<()>) -> Result<()> {
        if !self.writer {
            // Another session can have written since the open.
            let mut tail = Tail::default();
            for _ in 0..RELOADS {
                let seen = self.head.read()?;
                let same = || Ok(self.head.read()?.at == seen.at);
                if tail.step(&*self.fs, &seen.root.covers, &same, f)? {
                    return Ok(());
                }
            }
            return err(ErrorKind::Transient, "replay");
        }
        let (one, root) = self.publisher("replay")?;
        let view = self.log.lock().unwrap().view(&root.covers);
        drop(one);
        view.replay(&*self.fs, f)
    }
}
