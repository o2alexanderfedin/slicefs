//! The store over a [`FileStore`]: packs, index, root log, write log. It has
//! no code for one backend.

use crate::files::{FileKey, FileStore, Ns, ReadReq, list_all};
use crate::gc::{Gate, GcBox};
use crate::index::{Index, Run};
use crate::journal::Journal;
use crate::pack::{self, MAX_OBJECT};
use crate::root::{self, Root};
use crate::sorted::{ENTRY, ID, Loc, Sorted, Writer, encode_all, entry};
use lab_facade::{ErrorKind, HeadRecord, Meter, ObjId, Page, Result, StoreError, Version, World};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// The most items and bytes of one batch.
pub const BATCH_ITEMS: usize = 1024;
pub const BATCH_BYTES: usize = 4 << 20;
/// The most entries of one pack: this bounds the RAM of the index.
const PACK_ENTRIES: usize = 32 * 1024;
/// How often an object is looked up again when its bytes are not right.
const READS: usize = 3;
/// How often a Reader loads the index again for one look.
const RELOADS: usize = 5;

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
    root: Root,
    /// The end of a publish is not known: read the root log first.
    unknown: bool,
}

pub struct Store {
    pub world: Arc<dyn World>,
    pub fs: Arc<dyn FileStore>,
    pub writer: bool,
    pub epoch: u64,
    root: Mutex<RootState>,
    /// One commit at a time.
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
    /// Held for the time of a stream write; a GC starts when none runs.
    pub streams: RwLock<()>,
    /// The records of the last put. It has at most one batch.
    buffer: Mutex<Vec<u8>>,
}

/// A running call. Its objects survive a GC that starts beside it.
pub struct Call<'a> {
    store: &'a Store,
    id: u64,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut g = self.store.gate.lock().unwrap();
        g.running.remove(&self.id);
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
    pub fn open(world: Arc<dyn World>, fs: Arc<dyn FileStore>, writer: bool) -> Result<Store> {
        let root = if writer {
            take_over(&*fs)?
        } else {
            root::newest(&*fs)?.0
        };
        let own = root.epoch << 32;
        let log = Journal::open(&*fs, root.covered, own, writer)?;
        let store = Store {
            index: Index::new(fs.clone()),
            world,
            fs,
            writer,
            epoch: root.epoch,
            packs: Mutex::new(None),
            known: Mutex::default(),
            seq: AtomicU64::new(own),
            log: Mutex::new(log),
            root: Mutex::new(RootState {
                root,
                unknown: false,
            }),
            commits: Mutex::new(()),
            gate: Mutex::default(),
            gc: Mutex::default(),
            gc_on: AtomicBool::new(false),
            streams: RwLock::new(()),
            buffer: Mutex::default(),
        };
        if writer {
            store.fs.clean()?;
        }
        store.load()?;
        if writer {
            store.forget_old_runs()?;
            store.index.maintain(store.number())?;
        }
        Ok(store)
    }

    pub fn meter(&self) -> &Meter {
        self.world.meter()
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
    fn load(&self) -> Result<()> {
        let fs = &*self.fs;
        let mut runs = Index::load(fs)?.unwrap_or_default();
        let mut covered = BTreeSet::new();
        for r in &runs {
            covered.extend(r.packs.iter().copied());
        }
        let idx = list_all(fs, Ns::Idx)?;
        let mut mem = BTreeMap::new();
        let mut known: BTreeSet<u64> = idx.iter().copied().collect();
        for num in &idx {
            if !covered.contains(num) {
                let key = FileKey::new(Ns::Idx, *num);
                if let Some(file) = Sorted::open(fs, key, ENTRY)? {
                    let packs = vec![*num];
                    runs.insert(0, Arc::new(Run { file, packs }));
                }
            }
        }
        for num in list_all(fs, Ns::Pack)? {
            if known.contains(&num) {
                continue;
            }
            // A crash came before its Idx file, or a Reader looks while a
            // Writer works.
            if self.writer {
                fs.seal(FileKey::new(Ns::Pack, num))?;
            }
            let mut found = Vec::new();
            pack::scan(fs, FileKey::new(Ns::Pack, num), &mut |off, stored, body| {
                if let Some((id, raw)) = pack::object_head(body) {
                    let pack = num;
                    found.push((
                        id,
                        Loc {
                            pack,
                            off,
                            stored,
                            raw,
                        },
                    ));
                }
                Ok(())
            })?;
            if !self.writer {
                mem.extend(found);
            } else if found.is_empty() {
                fs.remove(&[FileKey::new(Ns::Pack, num)])?;
            } else {
                let entries = found.iter().map(|(id, l)| entry(id, l)).collect();
                runs.insert(0, Arc::new(self.write_idx(num, entries)?));
                known.insert(num);
            }
        }
        *self.known.lock().unwrap() = known;
        self.index.set(mem, runs);
        Ok(())
    }

    /// Removes the runs that a crash left out of the manifest.
    fn forget_old_runs(&self) -> Result<()> {
        let used: Vec<FileKey> = self.index.runs().iter().map(|r| r.file.key).collect();
        let nums = list_all(&*self.fs, Ns::Run)?.into_iter();
        let keys = nums.map(|n| FileKey::new(Ns::Run, n));
        let old: Vec<FileKey> = keys.filter(|k| !used.contains(k)).collect();
        self.fs.remove(&old)
    }

    /// Writes the Idx file of a pack. Gives the run of its entries.
    pub fn write_idx(&self, num: u64, mut entries: Vec<[u8; ENTRY]>) -> Result<Run> {
        entries.sort_unstable();
        entries.dedup_by(|a, b| a[..ID] == b[..ID]);
        let key = FileKey::new(Ns::Idx, num);
        let recs = entries.concat();
        let d = encode_all(key, ENTRY, &recs);
        self.fs.put_durable(key, &d, false)?;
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
            }),
            None => err(ErrorKind::Corrupt, "write_idx"),
        }
    }

    // ----- fence and root -----

    /// Fails for a Reader, and for a Writer that a newer one took over from:
    /// the newer one removed the root file of this session.
    pub fn fence(&self, op: &'static str) -> Result<()> {
        if !self.writer {
            return err(ErrorKind::Unsupported, op);
        }
        loop {
            let num = self.root.lock().unwrap().root.num;
            if self.fs.len(root::key(num))?.is_some() {
                return Ok(());
            }
            // A commit of this session takes the older file away too.
            if self.root.lock().unwrap().root.num == num {
                return err(ErrorKind::CasConflict, op);
            }
        }
    }

    pub fn head(&self) -> Result<Option<(HeadRecord, Version)>> {
        if self.writer {
            let (root, unknown) = self.root_now();
            if !unknown && self.fs.len(root::key(root.num))?.is_some() {
                return Ok(root.published());
            }
        }
        Ok(root::newest(&*self.fs)?.0.published())
    }

    fn root_now(&self) -> (Root, bool) {
        let s = self.root.lock().unwrap();
        (s.root.clone(), s.unknown)
    }

    /// The root of this session. After an unknown outcome the root log says
    /// what is true.
    fn settled(&self) -> Result<Root> {
        let (root, unknown) = self.root_now();
        if !unknown {
            return Ok(root);
        }
        let (now, _) = root::newest(&*self.fs)?;
        if now.epoch != self.epoch {
            return err(ErrorKind::CasConflict, "commit");
        }
        // The root can be there and not durable yet.
        self.fs.barrier(Ns::Root)?;
        let mut s = self.root.lock().unwrap();
        s.root = now.clone();
        s.unknown = false;
        Ok(now)
    }

    pub fn commit(&self, expected: Option<&Version>, head: &HeadRecord) -> Result<Version> {
        self.fence("commit")?;
        let covered = self.log.lock().unwrap().next;
        let _one = self.commits.lock().unwrap();
        let root = self.settled()?;
        let now = root.head.as_ref().map(|_| root.version());
        if now.as_ref() != expected {
            return err(ErrorKind::CasConflict, "commit");
        }
        self.barrier()?;
        let covered = covered.max(root.covered);
        let next = root.next(self.epoch, covered, Some(head.clone()));
        if let Err(e) = next.publish(&*self.fs) {
            self.root.lock().unwrap().unknown = e.kind == ErrorKind::Ambiguous;
            return Err(e);
        }
        let old = root.num;
        let version = next.version();
        self.root.lock().unwrap().root = next;
        // The head is published. What stays behind is removed later.
        let _ = self.fs.remove(&[root::key(old)]);
        let old = self.log.lock().unwrap().drop_before(covered);
        if !old.is_empty() {
            let _ = self.fs.remove(&old);
        }
        Ok(version)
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
            self.index.maintain(self.number())?;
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

    /// After Ok every object that was put before is durable.
    pub fn barrier(&self) -> Result<()> {
        if self.fs.info(Ns::Pack).barrier_seals {
            let mut active = self.packs.lock().unwrap();
            return self.seal_active(&mut active);
        }
        self.fs.barrier(Ns::Pack)
    }

    // ----- objects -----

    /// Starts a call that uses these objects.
    pub fn call(&self, ids: &[ObjId]) -> Call<'_> {
        let mut g = self.gate.lock().unwrap();
        g.calls += 1;
        let id = g.calls;
        g.running.insert(id, ids.to_vec());
        Call { store: self, id }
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
                    self.load()?;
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
        loop {
            let swaps = self.look(|| self.index.find(ids, &mut out))?;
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
        let call = self.call(out);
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
                self.load()?;
            }
            again = true;
            let want: Vec<ObjId> = todo.iter().map(|(i, _, _)| ids[*i]).collect();
            let found = self.find(call, &want)?;
            let mut reqs = Vec::new();
            let mut of = Vec::new();
            for (t, loc) in todo.iter_mut().zip(found) {
                let Some(l) = loc else {
                    sink(t.0, Got::Missing)?;
                    continue;
                };
                t.2 = if t.1 == Some(l) { t.2 + 1 } else { 1 };
                t.1 = Some(l);
                if t.2 > READS {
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
        Ok(self.find(None, ids)?.iter().map(Option::is_some).collect())
    }

    /// The length of an object, which is pinned.
    pub fn len_of(&self, id: &ObjId) -> Result<Option<u32>> {
        let call = self.call(&[*id]);
        let found = self.find(Some(&call), &[*id])?;
        Ok(found[0].map(|l| l.raw))
    }

    // ----- log -----

    pub fn log_append(&self, rec: &[u8]) -> Result<lab_facade::Lsn> {
        self.fence("log_append")?;
        self.log.lock().unwrap().append(&*self.fs, rec)
    }

    pub fn replay(&self, f: &mut dyn FnMut(lab_facade::Lsn, &[u8]) -> Result<()>) -> Result<()> {
        if !self.writer {
            // Another session can have written since the open.
            let covered = root::newest(&*self.fs)?.0.covered;
            let view = Journal::open(&*self.fs, covered, 0, false)?.view();
            return view.replay(&*self.fs, covered, f);
        }
        let _one = self.commits.lock().unwrap();
        let covered = self.settled()?.covered;
        let view = self.log.lock().unwrap().view();
        drop(_one);
        view.replay(&*self.fs, covered, f)
    }
}

/// Starts a new epoch: the next root. After this no older session can
/// publish, and after the removal of the older roots none can change
/// anything.
fn take_over(fs: &dyn FileStore) -> Result<Root> {
    loop {
        let (now, nums) = root::newest(fs)?;
        let next = now.next(now.epoch + 1, now.covered, now.head.clone());
        match next.publish(fs) {
            Ok(()) => {}
            // Another session was faster.
            Err(e) if e.kind == ErrorKind::CasConflict => continue,
            Err(e) => return Err(e),
        }
        root::remove_below(fs, &nums, next.num)?;
        return Ok(next);
    }
}
