//! The engine on the host: packs, index, pins.
//!
//! - A put adds objects to the open pack in RAM. A full pack, or a barrier,
//!   writes the pack with one call. So many small puts are one write.
//! - The index says where an object is. It is the only truth in a session;
//!   the tables of the packs are the truth after an open.
//! - A pin is an id. It is noted before the index is asked, so a GC never
//!   drops an object between the answer and its use. The pin of a put holds
//!   until a commit that started after it has given Ok.
//! - A pack that is not proven to be durable is copied at the open, also when
//!   it reads well. A failed sync of an earlier session can have lost it.
//! - A pack that does not read is damaged. While there is one, "does not
//!   exist" is not certain, so the answer is Corrupt.
//!
//! After a failed sync the engine is broken: the bytes that the sync did not
//! save still read well, and a later sync would not save them.

use crate::engine::{EngineInfo, GcId, GcPace, Level, ObjectEngine, Put, Sink};
use crate::gc::GcState;
use crate::index::{self, Builder, Merge, Run, Runs};
use crate::log::Log;
use crate::lower::{PackId, Packs, Roots, Scratch};
use crate::offload::Offload;
use crate::pack::{self, ENTRY, Loc, OpenPack, SealedPack, check, compress, corrupt};
use crate::pins::{self, Layers};
use crate::root::{self, Doomed, HeadValue, Ranges, err};
use crate::syncs::Sure;
use fastcdc::v2020;
use lab_facade::{
    ChunkParams, ChunkRef, Epoch, ErrorKind, Exec, GcReport, ObjId, Op, Page, Result, StoreError,
    Verdict, Version, World, names,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// The sizes that the engine works with. None of them is of one backend.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// The most bytes of a pack that one call writes, and that RAM holds.
    pub pack_bytes: usize,
    /// The most objects of a pack.
    pub pack_objects: usize,
    /// The most bytes of a pack that a GC writes in parts.
    pub gc_pack_bytes: u64,
    /// The bytes of a part.
    pub part_bytes: u64,
    /// The index entries that stay in RAM.
    pub index_in_ram: usize,
    /// The most items of one call.
    pub max_batch_items: usize,
    /// The most bytes of one put.
    pub max_batch_bytes: usize,
    /// The most bytes of one object.
    pub max_object_bytes: usize,
    /// Ranges of a pack that are this near are one read.
    pub read_gap: u64,
    /// The most bytes of one read of many objects.
    pub read_bytes: u64,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            pack_bytes: 8 << 20,
            pack_objects: 16 << 10,
            gc_pack_bytes: 64 << 20,
            part_bytes: 8 << 20,
            index_in_ram: 32 << 10,
            max_batch_items: 1024,
            max_batch_bytes: 4 << 20,
            max_object_bytes: 1 << 20,
            read_gap: 16 << 10,
            read_bytes: 1 << 20,
        }
    }
}

/// A pack that is written.
#[derive(Clone, Copy)]
pub struct PackMeta {
    pub id: PackId,
    /// All bytes of the pack.
    pub len: u64,
    /// The stored bytes of all its objects.
    pub data: u64,
}

pub struct State {
    /// New index entries.
    pub mem: BTreeMap<ObjId, Loc>,
    /// Older entries, from the oldest to the newest run.
    pub runs: Runs,
    /// Changes when an entry can be in another place than before.
    pub generation: u64,
    open: OpenPack,
    /// A pack that is being written. After an error it stays here.
    sealing: Option<Arc<SealedPack>>,
    /// The buffer of the last pack that was written.
    spare: Vec<u8>,
    pub packs: BTreeMap<u64, PackMeta>,
    /// The number of the next pack.
    next: u64,
    /// The ids of the puts and the gets that run.
    calls: HashMap<u64, Arc<[ObjId]>>,
    next_call: u64,
    pub gc: Option<GcState>,
    pub next_gc: u64,
    /// The puts that no commit covers.
    pub layers: Layers,
    /// The commits that started.
    commits: u64,
    /// The pack that was open when a commit started. It is of the layer that
    /// the commit ends, so later puts into it pin their ids.
    cut_pack: Option<u64>,
    /// Packs that were written and that no barrier came after.
    pub written: Vec<u64>,
    /// The packs that are durable for sure.
    pub proven: Ranges,
    /// Packs that read, but that a failed sync can have lost. Their objects
    /// are no hits for a put, and each barrier tries to copy them.
    pub suspect: BTreeSet<u64>,
    /// Packs that do not read, and their lengths.
    pub damaged: BTreeMap<u64, (PackId, u64)>,
    /// What a Reader read the tables for.
    seen: Seen,
}

/// The versions of the head and of the doomed list.
type Seen = (Option<Version>, Option<Version>);

/// How a pack list reads.
#[derive(Default)]
struct Loaded {
    mem: BTreeMap<ObjId, Loc>,
    runs: Runs,
    packs: BTreeMap<u64, PackMeta>,
    damaged: BTreeMap<u64, (PackId, u64)>,
}

impl State {
    /// A new pack number.
    pub fn new_pack(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    /// Every later put goes to a pack with this number or a higher one.
    /// An empty open pack gets a new number first: a GC may have written
    /// packs after it got the one that it has.
    pub fn bound(&mut self) -> u64 {
        if self.open.entries.is_empty() {
            self.open.num = self.new_pack();
        }
        self.open.num
    }

    /// The place of an object that a put may count on.
    fn sure(&self, l: &Loc) -> bool {
        !self.suspect.contains(&l.pack)
    }

    /// The packs of puts that no commit covers.
    pub fn uncommitted(&self) -> BTreeSet<u64> {
        let packs = self.layers.all.iter().flat_map(|l| &l.packs);
        packs.copied().collect()
    }

    /// The ids of the calls that run now.
    pub fn running(&self) -> impl Iterator<Item = &ObjId> {
        self.calls.values().flat_map(|c| c.iter())
    }
}

pub struct HostEngine {
    pub packs: Arc<dyn Packs>,
    pub roots: Arc<dyn Roots>,
    pub scratch: Arc<dyn Scratch>,
    pub world: Arc<dyn World>,
    pub offload: Offload,
    pub t: Tuning,
    reader: bool,
    pub ep: Epoch,
    broken: AtomicBool,
    state: Mutex<State>,
    /// One sync of a space runs at a time. So a thread whose bytes a failed
    /// sync lost sees that.
    blob_turn: Mutex<()>,
    root_turn: Mutex<()>,
    log_turn: Mutex<()>,
    /// A Reader reads the tables in one thread at a time.
    load_turn: Mutex<()>,
    pins_turn: Mutex<()>,
    /// One pack is written at a time.
    seal_turn: Mutex<()>,
    /// Held by what puts index runs together, and by a sweep.
    pub index_turn: Mutex<()>,
    /// Held by a GC. The packs that it removes.
    pub doomed: Mutex<Doomed>,
}

/// Takes the stored bytes of an object, by the index of its id.
type Stored<'a> = dyn FnMut(usize, Option<(&Loc, &[u8])>) -> Result<()> + 'a;

/// Ends the note of a running call.
struct Call<'a> {
    e: &'a HostEngine,
    n: u64,
    /// Of a put: its ids, and the commits that had started.
    put: Option<(Arc<[ObjId]>, u64)>,
    /// The ids that stay pinned until a commit.
    hits: Vec<ObjId>,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut st = self.e.state();
        if let Some((ids, commits)) = &self.put {
            let all = *commits != st.commits;
            let keep = if all { &ids[..] } else { &self.hits };
            st.layers.newest().pins.add(keep);
        }
        st.calls.remove(&self.n);
    }
}

/// A stream that runs.
pub struct Stream<'a>(&'a HostEngine);

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        self.0.state().layers.streams -= 1;
    }
}

/// The store can change each time that a call looks for an object.
const LOOKS: usize = 16;

/// The lower layer of an engine.
pub struct Lower {
    pub packs: Arc<dyn Packs>,
    pub roots: Arc<dyn Roots>,
    pub scratch: Arc<dyn Scratch>,
}

impl HostEngine {
    /// Reads the tables of all packs. `doomed` are packs to leave out. A
    /// Reader changes nothing.
    pub fn open(
        low: Lower,
        world: &Arc<dyn World>,
        t: Tuning,
        ep: Epoch,
        head: &HeadValue,
        doomed: Doomed,
        reader: bool,
    ) -> Result<Self> {
        // The number of a pack starts with the epoch, so no other session
        // makes the same one.
        // A Reader makes no pack, and its number is of no pack.
        let first = if reader { u64::MAX - 1 } else { ep.0 << 32 };
        // The lower layer has limits too.
        let mut t = t;
        let most = usize::try_from(low.packs.max_write()).unwrap_or(usize::MAX);
        t.pack_bytes = t.pack_bytes.min(most);
        t.part_bytes = t.part_bytes.max(low.packs.min_part()).max(
            t.gc_pack_bytes
                .div_ceil(u64::from(low.packs.max_parts().max(1))),
        );
        let e = HostEngine {
            packs: low.packs,
            roots: low.roots,
            scratch: low.scratch,
            world: world.clone(),
            offload: match reader {
                true => Offload::none(world),
                false => Offload::new(world),
            },
            t,
            reader,
            ep,
            broken: AtomicBool::new(false),
            state: Mutex::new(State {
                mem: BTreeMap::new(),
                runs: Vec::new(),
                generation: 0,
                open: OpenPack::new(first, Vec::new(), if reader { 0 } else { t.pack_bytes }),
                spare: Vec::new(),
                sealing: None,
                packs: BTreeMap::new(),
                next: first + 1,
                calls: HashMap::new(),
                next_call: 0,
                gc: None,
                next_gc: 1,
                layers: Layers::new(),
                commits: 0,
                cut_pack: None,
                written: Vec::new(),
                proven: Ranges::default(),
                suspect: BTreeSet::new(),
                damaged: BTreeMap::new(),
                seen: (None, None),
            }),
            blob_turn: Mutex::new(()),
            root_turn: Mutex::new(()),
            log_turn: Mutex::new(()),
            load_turn: Mutex::new(()),
            pins_turn: Mutex::new(()),
            seal_turn: Mutex::new(()),
            index_turn: Mutex::new(()),
            doomed: Mutex::new(doomed),
        };
        let (proven, gone) = {
            let doomed = e.doomed.lock().unwrap();
            let mut proven = head.proven.clone();
            proven.join(&doomed.proven);
            (proven, doomed.packs.clone())
        };
        if !reader {
            e.packs.remove(&gone)?;
        }
        e.load(&gone, proven, (None, None))?;
        if !reader {
            let before = e.proven();
            e.renew()?;
            let after = e.proven();
            if after != before && !e.packs.durable_on_return() {
                // So the next open makes no copies of them again.
                let mut doomed = e.doomed.lock().unwrap();
                doomed.publish(&*e.roots, ep, gone, after)?;
                e.root_barrier()?;
            }
        }
        Ok(e)
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Makes the index from the pack tables. `gone` are packs to leave out.
    fn load(&self, gone: &[PackId], proven: Ranges, seen: Seen) -> Result<()> {
        /// A pack can go away after the list. Then its objects are in a newer
        /// pack, so the list is read again.
        const TRIES: usize = 8;
        let gone: HashSet<PackId> = gone.iter().copied().collect();
        for n in 1..=TRIES {
            let (new, vanished) = self.read_packs(&gone, &proven)?;
            if vanished && n < TRIES {
                continue;
            }
            let mut st = self.state();
            let old = std::mem::replace(&mut st.runs, new.runs);
            st.mem = new.mem;
            st.packs = new.packs;
            st.damaged = new.damaged;
            if !self.reader && !self.packs.durable_on_return() {
                let unproven = st.packs.keys().filter(|n| !proven.has(**n));
                st.suspect = unproven.copied().collect();
            }
            st.proven = proven;
            st.seen = seen;
            st.generation += 1;
            drop(st);
            drop(old);
            break;
        }
        Ok(())
    }

    fn read_packs(&self, gone: &HashSet<PackId>, proven: &Ranges) -> Result<(Loaded, bool)> {
        let mut found: BTreeMap<u64, (PackId, u64)> = BTreeMap::new();
        self.packs.each(&mut |id, len| {
            if gone.contains(&id) {
                return Ok(());
            }
            if !self.reader && id.num >> 32 >= self.ep.0 {
                // A newer Writer is there. Or a crash took this epoch back,
                // and an older session had it.
                return err(ErrorKind::CasConflict, "epoch");
            }
            match found.insert(id.num, (id, len)) {
                Some((old, _)) if old != id => Err(corrupt("two packs have one number")),
                _ => Ok(()),
            }
        })?;
        // A later pack wins. So a copy that is not proven wins over no proven
        // one, and losing it loses nothing.
        let mut found: Vec<(PackId, u64)> = found.into_values().collect();
        found.sort_by_key(|(id, _)| (proven.has(id.num), id.num));
        let mut new = Loaded::default();
        let mut vanished = false;
        for (id, len) in found {
            if is_cut(id, len) {
                // A cut write, and no barrier with Ok came after it. But a
                // proven pack was whole.
                if proven.has(id.num) {
                    new.damaged.insert(id.num, (id, len));
                }
                continue;
            }
            match read_table(&*self.packs, id, len) {
                Ok(entries) => {
                    new.packs.insert(id.num, meta(id, len, &entries));
                    new.mem.extend(entries);
                    if new.mem.len() >= self.t.index_in_ram {
                        let full = std::mem::take(&mut new.mem);
                        new.runs.push(Arc::new(Run::Mem(full)));
                        index::settle(&self.scratch, &mut new.runs)?;
                    }
                }
                Err(e) if matches!(e.kind, ErrorKind::Corrupt | ErrorKind::NotFound) => {
                    vanished |= e.kind == ErrorKind::NotFound;
                    new.damaged.insert(id.num, (id, len));
                }
                Err(e) => return Err(e),
            }
        }
        Ok((new, vanished))
    }

    /// Takes a pack in. Entries that are there already win, but for the ones
    /// in a suspect pack.
    pub fn adopt(&self, id: PackId, len: u64) -> Result<PackMeta> {
        let entries = read_table(&*self.packs, id, len)?;
        let pack = meta(id, len, &entries);
        for part in entries.chunks(self.t.max_batch_items) {
            self.roll()?;
            let ids: Vec<ObjId> = part.iter().map(|(id, _)| *id).collect();
            loop {
                let (found, generation) = self.find(&ids)?;
                let mut st = self.state();
                if st.generation != generation {
                    continue;
                }
                self.add_pack(&mut st, pack);
                let sure = st.sure(&Loc {
                    pack: id.num,
                    ..part[0].1
                });
                for ((id, l), there) in part.iter().zip(found) {
                    let there = st.mem.get(id).copied().or(there);
                    if there.is_none_or(|t| sure && !st.sure(&t)) {
                        st.mem.insert(*id, *l);
                    }
                }
                break;
            }
        }
        // A pack with no object.
        self.add_pack(&mut self.state(), pack);
        Ok(pack)
    }

    /// Nobody trusts a pack that is not proven to be durable.
    fn add_pack(&self, st: &mut State, pack: PackMeta) {
        let n = pack.id.num;
        st.packs.insert(n, pack);
        if self.packs.durable_on_return() {
            st.proven.add(n);
        } else if !self.reader && !st.proven.has(n) {
            st.suspect.insert(n);
        }
    }

    /// Copies the objects of the suspect packs. A pack that does not read as
    /// a whole stays suspect.
    pub fn renew(&self) -> Result<()> {
        let suspect: Vec<PackMeta> = {
            let mut st = self.state();
            let st = &mut *st;
            if self.packs.durable_on_return() {
                // A pack that is there is durable.
                st.packs.keys().for_each(|n| st.proven.add(*n));
            }
            let packs = &st.packs;
            st.suspect
                .iter()
                .filter_map(|n| packs.get(n).copied())
                .collect()
        };
        if suspect.is_empty() {
            return Ok(());
        }
        let mut whole = Vec::new();
        self.compact(&suspect, &mut whole, &mut 0)?;
        let mut st = self.state();
        whole.iter().for_each(|p| {
            st.suspect.remove(&p.num);
        });
        Ok(())
    }

    /// Tries the damaged packs again. True: one of them reads now. No GC
    /// runs meanwhile.
    pub fn heal(&self, _gc: &Doomed) -> Result<bool> {
        let damaged: Vec<(PackId, u64)> = self.state().damaged.values().copied().collect();
        let mut healed = false;
        for (id, len) in damaged {
            if is_cut(id, len) {
                continue;
            }
            match self.adopt(id, len) {
                Ok(_) => {
                    self.state().damaged.remove(&id.num);
                    healed = true;
                }
                Err(e) if matches!(e.kind, ErrorKind::Corrupt | ErrorKind::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        if healed {
            self.renew()?;
        }
        Ok(healed)
    }

    /// The same beside calls. While a GC looks at the packs, no pack comes
    /// back. Then the caller tries again later.
    fn heal_now(&self) -> Result<bool> {
        if self.reader {
            // It has no GC. Another thread may try the packs now.
            return self.heal(&self.doomed.lock().unwrap());
        }
        match self.doomed.try_lock() {
            Ok(gc) => self.heal(&gc),
            Err(_) => err(ErrorKind::Transient, "heal"),
        }
    }

    /// Takes in the packs that the list of a Reader left out.
    fn late_packs(&self, doomed: &[PackId]) -> Result<bool> {
        let mut new = Vec::new();
        self.packs.each(&mut |id, len| {
            let st = self.state();
            let known = st.packs.contains_key(&id.num) || st.damaged.contains_key(&id.num);
            if !known && !doomed.contains(&id) && !is_cut(id, len) {
                new.push((id, len));
            }
            Ok(())
        })?;
        let mut any = false;
        for (id, len) in new {
            match self.adopt(id, len) {
                Ok(_) => any = true,
                Err(e) if e.kind == ErrorKind::NotFound => {}
                Err(e) if e.kind == ErrorKind::Corrupt => {
                    self.state().damaged.insert(id.num, (id, len));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(any)
    }

    /// An object was not found. True: look again. False: it does not exist.
    /// An older Writer knows nothing of that, so it gets CasConflict.
    /// `generation` is the one that the caller looked at.
    fn absent(&self, generation: u64) -> Result<bool> {
        let mut again = false;
        if self.reader {
            let _turn = self.load_turn.lock().unwrap();
            if self.state().generation != generation {
                // Another thread read the tables again.
                return Ok(true);
            }
            let head = root::load(&*self.roots)?;
            let doomed = Doomed::load(&*self.roots)?;
            let (head, version) = head.map_or((HeadValue::default(), None), |(h, v)| (h, Some(v)));
            let seen = (version, doomed.version.clone());
            let stale = {
                let st = self.state();
                // Late packs filled the map, so it goes to a file.
                st.seen != seen || st.mem.len() > self.t.index_in_ram
            };
            if stale {
                let mut proven = head.proven;
                proven.join(&doomed.proven);
                self.load(&doomed.packs, proven, seen)?;
                again = true;
            } else {
                again = self.late_packs(&doomed.packs)?;
            }
        } else {
            root::check(&*self.roots, self.ep)?;
        }
        if !self.state().damaged.is_empty() {
            again |= self.heal_now()?;
            if !again {
                return Err(corrupt("a pack is damaged"));
            }
        }
        Ok(again)
    }

    /// Like `find`, but `None` is certain.
    fn find_sure(&self, ids: &[ObjId]) -> Result<Vec<Option<Loc>>> {
        for _ in 0..LOOKS {
            let (found, generation) = self.find(ids)?;
            if found.iter().all(Option::is_some) || !self.absent(generation)? {
                return Ok(found);
            }
        }
        err(ErrorKind::Transient, "find")
    }

    /// Fails after a failed sync.
    pub fn alive(&self) -> Result<()> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(StoreError::with(
                ErrorKind::Io,
                "engine",
                "a sync failed; open again",
            ));
        }
        Ok(())
    }

    /// Notes a failed sync. Transient and TimedOut changed nothing.
    pub fn synced<T>(&self, r: Result<T>) -> Result<T> {
        if let Err(e) = &r
            && !matches!(e.kind, ErrorKind::Transient | ErrorKind::TimedOut)
        {
            self.broken.store(true, Ordering::SeqCst);
        }
        r
    }

    /// After Ok each pack that was written before is durable. In an open it
    /// can be not sure: then no pack counts as proven.
    pub fn blob_barrier(&self) -> Result<()> {
        let _turn = self.blob_turn.lock().unwrap();
        self.alive()?;
        let done = std::mem::take(&mut self.state().written);
        // A space that needs no sync makes nothing of it.
        let r = self.synced(self.packs.barrier());
        let mut st = self.state();
        match &r {
            Ok(Sure::Yes) => done.into_iter().for_each(|n| st.proven.add(n)),
            _ => st.written.extend(done),
        }
        r.map(drop)
    }

    /// After Ok each swap before is durable.
    pub fn root_barrier(&self) -> Result<()> {
        let _turn = self.root_turn.lock().unwrap();
        self.alive()?;
        self.synced(self.roots.barrier()).map(drop)
    }

    /// After Ok each log record before is durable.
    pub fn log_sync(&self, log: &Log) -> Result<()> {
        let _turn = self.log_turn.lock().unwrap();
        self.alive()?;
        self.synced(log.sync())
    }

    /// The packs that are durable for sure.
    pub fn proven(&self) -> Ranges {
        self.state().proven.clone()
    }

    /// A stream starts.
    pub fn stream(&self) -> Stream<'_> {
        self.state().layers.streams += 1;
        Stream(self)
    }

    /// A commit starts. The puts that returned before it are the ones that
    /// it ends the pins of.
    pub fn commit_begins(&self) -> Option<u64> {
        let mut st = self.state();
        let open = (!st.open.entries.is_empty()).then_some(st.open.num);
        if st.layers.streams == 0 {
            st.layers.newest().packs.extend(open);
            st.cut_pack = open;
            st.commits += 1;
        }
        st.layers.cut()
    }

    /// A commit gave Ok.
    pub fn commit_ended(&self, cut: Option<u64>) {
        self.state().layers.end(cut);
    }

    /// The check of each changing call.
    pub fn check(&self, ep: Epoch) -> Result<()> {
        self.alive()?;
        root::check(&*self.roots, ep).map(drop)
    }

    pub fn offered(&self, op: Op, via: Exec) -> Result<bool> {
        match via {
            Exec::Device if !self.offload.ops().has(op) => err(ErrorKind::Unsupported, "device"),
            Exec::Device => Ok(true),
            Exec::Auto | Exec::Host => Ok(false),
        }
    }

    fn limit(&self, n: usize) -> Result<()> {
        if n > self.t.max_batch_items {
            return err(ErrorKind::Unsupported, "batch");
        }
        Ok(())
    }

    /// Pins ids for a running GC, and for a GC that starts during the call.
    fn pin(&self, ids: &[ObjId], put: bool) -> Result<Call<'_>> {
        let ids: Arc<[ObjId]> = ids.into();
        let call = {
            let mut st = self.state();
            if let Some(gc) = &mut st.gc {
                gc.touch(&ids);
            }
            let n = st.next_call;
            st.next_call += 1;
            st.calls.insert(n, ids.clone());
            Call {
                e: self,
                n,
                put: put.then_some((ids, st.commits)),
                hits: Vec::new(),
            }
        };
        self.spill()?;
        Ok(call)
    }

    /// Moves many pins to a file.
    fn spill(&self) -> Result<()> {
        let Ok(_turn) = self.pins_turn.try_lock() else {
            return Ok(());
        };
        loop {
            let old = {
                let st = self.state();
                let mut sets = st.layers.all.iter().map(|l| &l.pins);
                let gc = st.gc.as_ref().and_then(|g| g.touched.full());
                sets.find_map(pins::Pins::full).or(gc)
            };
            let Some(old) = old else { return Ok(()) };
            let new = pins::settle(&self.scratch, &old)?;
            let mut st = self.state();
            for l in &mut st.layers.all {
                l.pins.settled(&old, new.clone());
            }
            if let Some(g) = &mut st.gc {
                g.touched.settled(&old, new.clone());
            }
        }
    }

    /// The places of objects, and the generation that they are of.
    pub fn find(&self, ids: &[ObjId]) -> Result<(Vec<Option<Loc>>, u64)> {
        let (mut out, runs, generation) = {
            let st = self.state();
            let out: Vec<Option<Loc>> = ids.iter().map(|id| st.mem.get(id).copied()).collect();
            (out, st.runs.clone(), st.generation)
        };
        for (id, l) in ids.iter().zip(&mut out) {
            if l.is_none() {
                *l = index::find(&runs, id)?;
            }
        }
        Ok((out, generation))
    }

    /// A put stores again what is in a suspect pack.
    fn distrust(&self, found: &mut [Option<Loc>]) {
        let st = self.state();
        for l in found {
            *l = l.filter(|l| st.sure(l));
        }
    }

    /// The length of an object, which this pins.
    pub fn look(&self, id: &ObjId) -> Result<Option<u64>> {
        let _call = self.pin(&[*id], false)?;
        Ok(self.find_sure(&[*id])?[0].map(|l| u64::from(l.raw)))
    }

    /// Moves a full map of new entries to a scratch file, and puts small
    /// runs together.
    pub fn roll(&self) -> Result<()> {
        if self.reader {
            return Ok(());
        }
        let in_ram = {
            let mut st = self.state();
            if st.mem.len() < self.t.index_in_ram {
                return Ok(());
            }
            let full = std::mem::take(&mut st.mem);
            st.runs.push(Arc::new(Run::Mem(full)));
            st.generation += 1;
            let mem = st.runs.iter().filter(|r| matches!(&***r, Run::Mem(_)));
            mem.count()
        };
        // A sweep can take long, so a few maps may wait for it in RAM.
        let _turn = match self.index_turn.try_lock() {
            Ok(turn) => turn,
            Err(_) if in_ram <= 4 => return Ok(()),
            Err(_) => self.index_turn.lock().unwrap(),
        };
        loop {
            let (at, old) = {
                let st = self.state();
                let runs = &st.runs;
                match index::unsettled(runs) {
                    Some(r) => (r.start, runs[r].to_vec()),
                    None => return Ok(()),
                }
            };
            let new = Arc::new(index::merged(&self.scratch, &old)?);
            let mut st = self.state();
            // With the turn, only new runs at the end came in between.
            st.runs.splice(at..at + old.len(), [new]);
            st.generation += 1;
        }
    }

    /// Writes the open pack. After Ok every earlier put is in a pack.
    pub fn seal(&self) -> Result<()> {
        let _turn = self.seal_turn.lock().unwrap();
        loop {
            let pack = {
                let mut st = self.state();
                if st.sealing.is_none() {
                    if st.open.entries.is_empty() {
                        return Ok(());
                    }
                    let num = st.new_pack();
                    let old = std::mem::take(&mut st.spare);
                    let new = OpenPack::new(num, old, self.t.pack_bytes);
                    let full = std::mem::replace(&mut st.open, new);
                    if st.cut_pack != Some(full.num) {
                        st.layers.newest().packs.insert(full.num);
                    }
                    st.cut_pack = None;
                    st.sealing = Some(Arc::new(full.seal()));
                }
                st.sealing.clone()
            };
            let Some(pack) = pack else { return Ok(()) };
            self.packs.write(pack.id, &pack.data)?;
            let mut st = self.state();
            let data = pack.id.len - table_len(&pack.data);
            let meta = PackMeta {
                id: pack.id,
                len: pack.id.len,
                data,
            };
            st.packs.insert(pack.id.num, meta);
            st.written.push(pack.id.num);
            st.sealing = None;
            // Nobody else has it now.
            if let Some(p) = Arc::into_inner(pack) {
                st.spare = p.data;
            }
        }
    }

    /// A barrier with no check of the epoch. The caller's next swap is that
    /// check.
    pub fn flush(&self) -> Result<()> {
        self.alive()?;
        if !self.state().suspect.is_empty() {
            let gc = self.doomed.lock().unwrap();
            return self.flush_in(&gc);
        }
        self.seal()?;
        self.blob_barrier()
    }

    /// The same, when the caller has the lock of the GC. A GC must not look
    /// at the packs while copies come in beside it.
    pub fn flush_in(&self, _gc: &Doomed) -> Result<()> {
        self.alive()?;
        self.renew()?;
        self.seal()?;
        self.blob_barrier()
    }

    /// Gives the stored bytes of objects, in any order. `None`: there is no
    /// such object. Too few bytes: the pack does not have them.
    fn read_each(&self, ids: &[ObjId], f: &mut Stored<'_>) -> Result<()> {
        let mut todo: Vec<(usize, Option<Loc>)> = (0..ids.len()).map(|i| (i, None)).collect();
        let mut looks = 0;
        while !todo.is_empty() {
            looks += 1;
            if looks > LOOKS {
                return err(ErrorKind::Transient, "get");
            }
            let asked: Vec<ObjId> = todo.iter().map(|(i, _)| ids[*i]).collect();
            let (found, generation) = self.find(&asked)?;
            let mut staged: Vec<(usize, Loc, Vec<u8>)> = Vec::new();
            let mut stored: Vec<(PackId, Loc, usize)> = Vec::new();
            let mut again = Vec::new();
            let mut gone = Vec::new();
            {
                let st = self.state();
                for ((i, before), loc) in todo.iter().zip(found) {
                    let Some(l) = loc else {
                        gone.push(*i);
                        continue;
                    };
                    let sealing = st.sealing.as_ref().filter(|p| p.id.num == l.pack);
                    if l.pack == st.open.num {
                        staged.push((*i, l, pack::slice(&st.open.data, &l).to_vec()));
                    } else if let Some(p) = sealing {
                        staged.push((*i, l, pack::slice(&p.data, &l).to_vec()));
                    } else if let Some(p) = st.packs.get(&l.pack) {
                        stored.push((p.id, l, *i));
                    } else if *before == Some(l) {
                        // The index still says so: the pack is lost.
                        staged.push((*i, l, Vec::new()));
                    } else {
                        again.push((*i, Some(l)));
                    }
                }
            }
            let mut look: Vec<(usize, Option<Loc>)> = Vec::new();
            if !gone.is_empty() && self.absent(generation)? {
                look.extend(gone.iter().map(|i| (*i, None)));
                gone.clear();
            }
            for i in gone {
                f(i, None)?;
            }
            for (i, l, d) in &staged {
                f(*i, Some((l, d)))?;
            }
            stored.sort_by_key(|(p, l, _)| (p.num, l.off));
            let mut buf = Vec::new();
            for group in self.groups(&stored) {
                let (id, first, _) = group[0];
                let end = group.iter().map(|(_, l, _)| end_of(l)).max().unwrap_or(0);
                buf.clear();
                buf.resize((end - u64::from(first.off)) as usize, 0);
                let n = match self.packs.read(id, u64::from(first.off), &mut buf) {
                    // A GC moved its objects, so look again.
                    Err(e) if e.kind == ErrorKind::NotFound => {
                        again.extend(group.iter().map(|(_, l, i)| (*i, Some(*l))));
                        continue;
                    }
                    r => r?,
                };
                for (_, l, i) in group {
                    let at = (l.off - first.off) as usize;
                    let to = (at + l.stored as usize).min(n);
                    f(*i, Some((l, &buf[at.min(to)..to])))?;
                }
            }
            if !again.is_empty() {
                self.forget(&again, &todo)?;
            }
            again.extend(look);
            todo = again;
        }
        Ok(())
    }

    /// Packs that are gone two times at the same place are lost. A Reader
    /// can be behind, so it reads the tables again.
    fn forget(
        &self,
        again: &[(usize, Option<Loc>)],
        before: &[(usize, Option<Loc>)],
    ) -> Result<()> {
        let old: HashMap<usize, Option<Loc>> = before.iter().copied().collect();
        if again.iter().any(|(i, l)| old.get(i) == Some(l)) {
            return Err(corrupt("pack is lost"));
        }
        if self.reader {
            let _turn = self.load_turn.lock().unwrap();
            let head = root::load(&*self.roots)?;
            let doomed = Doomed::load(&*self.roots)?;
            let (head, version) = head.map_or((HeadValue::default(), None), |(h, v)| (h, Some(v)));
            let mut proven = head.proven;
            proven.join(&doomed.proven);
            self.load(&doomed.packs, proven, (version, doomed.version))?;
        }
        Ok(())
    }

    /// Splits sorted places into reads.
    fn groups<'a>(&self, all: &'a [(PackId, Loc, usize)]) -> Vec<&'a [(PackId, Loc, usize)]> {
        let mut out = Vec::new();
        let mut start = 0;
        for i in 1..=all.len() {
            let same = i < all.len() && {
                let (p, l, _) = &all[i];
                let (q, first, _) = &all[start];
                let end = end_of(&all[i - 1].1);
                p == q
                    && u64::from(l.off) <= end + self.t.read_gap
                    && end_of(l) - u64::from(first.off) <= self.t.read_bytes
            };
            if !same {
                out.push(&all[start..i]);
                start = i;
            }
        }
        out.retain(|g| !g.is_empty());
        out
    }

    /// Compares device verdicts with the host: each bad one, and a sample.
    fn confirm(&self, objects: &[(ObjId, Vec<u8>)], good: &mut [bool]) {
        let mut look: HashSet<usize> = (0..good.len()).filter(|i| !good[*i]).collect();
        look.extend(self.offload.sample(good.len()));
        let hash = |i: usize| ObjId::of(&objects[i].1) == objects[i].0;
        if look.into_iter().any(|i| good[i] != hash(i)) {
            // The device gave one wrong answer, so none of them counts.
            for (i, g) in good.iter_mut().enumerate() {
                *g = hash(i);
            }
        }
    }
}

/// The write of the pack was cut. The name of a pack in parts has no length,
/// because it comes whole or not at all.
pub fn is_cut(id: PackId, len: u64) -> bool {
    id.len != 0 && id.len != len
}

fn meta(id: PackId, len: u64, entries: &[(ObjId, Loc)]) -> PackMeta {
    let data = entries.iter().map(|(_, l)| u64::from(l.stored)).sum();
    PackMeta { id, len, data }
}

/// Reads a table. One wrong read is no damage.
pub fn read_table(packs: &dyn Packs, id: PackId, len: u64) -> Result<Vec<(ObjId, Loc)>> {
    for _ in 0..2 {
        match pack::read_table(packs, id, len) {
            Err(e) if e.kind == ErrorKind::Corrupt => {}
            r => return r,
        }
    }
    pack::read_table(packs, id, len)
}

fn end_of(l: &Loc) -> u64 {
    u64::from(l.off) + u64::from(l.stored)
}

/// The bytes of the table and the tail of a sealed pack.
fn table_len(pack: &[u8]) -> u64 {
    let tail = &pack[pack.len() - 32..];
    u64::from(pack::u32_at(tail, 8)) * ENTRY as u64 + 32
}

impl ObjectEngine for HostEngine {
    fn info(&self) -> EngineInfo {
        EngineInfo {
            level: Level::Objects,
            max_batch_items: self.t.max_batch_items,
            max_batch_bytes: self.t.max_batch_bytes,
            max_object_bytes: self.t.max_object_bytes,
            durable_on_return: false,
            fencing: true,
            ops: self.offload.ops(),
        }
    }

    fn put_batch(
        &self,
        ep: Epoch,
        items: &[&[u8]],
        ids: &mut Vec<ObjId>,
        out: &mut Vec<Put>,
    ) -> Result<()> {
        ids.clear();
        out.clear();
        self.limit(items.len())?;
        let bytes: usize = items.iter().map(|d| d.len()).sum();
        if bytes > self.t.max_batch_bytes || items.iter().any(|d| d.len() > self.t.max_object_bytes)
        {
            return err(ErrorKind::Unsupported, "put");
        }
        let hashed: Vec<ObjId> = items.iter().map(|d| ObjId::of(d)).collect();
        let mut call = self.pin(&hashed, true)?;
        self.check(ep)?;
        self.roll()?;
        let (mut found, mut generation) = self.find(&hashed)?;
        self.distrust(&mut found);
        let mut missing: Vec<(usize, Option<Vec<u8>>)> = Vec::new();
        let mut seen = HashSet::new();
        for (i, l) in found.iter().enumerate() {
            let new = l.is_none() && seen.insert(hashed[i]);
            if new {
                missing.push((i, compress(items[i])));
            }
            out.push(if new { Put::New } else { Put::Dup });
            if l.is_some() {
                call.hits.push(hashed[i]);
            }
        }
        while !missing.is_empty() {
            let mut st = self.state();
            if st.generation != generation {
                // Another call stored one of them, and it is in a run now.
                drop(st);
                let asked: Vec<ObjId> = missing.iter().map(|(i, _)| hashed[*i]).collect();
                let (mut now, g) = self.find(&asked)?;
                self.distrust(&mut now);
                generation = g;
                let mut now = now.into_iter();
                missing.retain(|(i, _)| {
                    let there = now.next().flatten().is_some();
                    if there {
                        out[*i] = Put::Dup;
                        call.hits.push(hashed[*i]);
                    }
                    !there
                });
                continue;
            }
            missing.retain(|(i, _)| {
                let there = st.mem.get(&hashed[*i]).is_some_and(|l| st.sure(l));
                if there {
                    out[*i] = Put::Dup;
                    call.hits.push(hashed[*i]);
                }
                !there
            });
            let stored = |(i, z): &(usize, Option<Vec<u8>>)| match z {
                Some(z) => z.len(),
                None => items[*i].len(),
            };
            let need: usize = missing.iter().map(stored).sum();
            let many = st.open.entries.len() + missing.len() > self.t.pack_objects;
            if !st.open.entries.is_empty()
                && (many || st.open.size_with(need, missing.len()) > self.t.pack_bytes)
            {
                drop(st);
                self.seal()?;
                continue;
            }
            for (i, z) in missing.drain(..) {
                let (d, kind) = match &z {
                    Some(z) => (z.as_slice(), 1),
                    None => (items[i], 0),
                };
                let loc = st.open.append(hashed[i], d, items[i].len(), kind);
                if st.cut_pack == Some(loc.pack) {
                    call.hits.push(hashed[i]);
                }
                st.mem.insert(hashed[i], loc);
            }
        }
        *ids = hashed;
        Ok(())
    }

    fn get_batch(&self, ids: &[ObjId], via: Exec, sink: &mut Sink<'_>) -> Result<()> {
        self.limit(ids.len())?;
        let device = self.offered(Op::Decompress, via)?;
        let _call = self.pin(ids, false)?;
        self.read_each(ids, &mut |i, found| {
            let Some((l, stored)) = found else {
                return sink(i, None);
            };
            if device && l.kind == 1 && stored.len() == l.stored as usize {
                let d = self.offload.decompress(stored, l.raw as usize);
                // The host checks all bytes, so a lie changes nothing.
                if let Some(d) = d.filter(|d| ObjId::of(d) == ids[i]) {
                    return sink(i, Some(&d));
                }
            }
            match check(&ids[i], l, stored) {
                Some(d) => sink(i, Some(&d)),
                None => Err(corrupt("get")),
            }
        })
    }

    fn contains_batch(&self, ids: &[ObjId], via: Exec, out: &mut Vec<bool>) -> Result<()> {
        out.clear();
        self.limit(ids.len())?;
        if self.offered(Op::Exists, via)? {
            let (mut table, runs) = {
                let st = self.state();
                let mem = ids.iter().filter(|id| st.mem.contains_key(id));
                (mem.copied().collect::<Vec<_>>(), st.runs.clone())
            };
            for id in ids {
                for r in &runs {
                    r.near(id, &mut table)?;
                }
            }
            table.sort_unstable();
            table.dedup();
            let there = self.offload.exists(&table, ids);
            let right = |got: &Vec<bool>| {
                let host = |i: usize| table.binary_search(&ids[i]).is_ok();
                let mut look = self.offload.sample(got.len());
                look.extend((0..got.len()).filter(|i| got[*i]));
                look.into_iter().all(|i| got[i] == host(i))
            };
            // What is not there is looked at by the host.
            if let Some(got) = there.filter(right)
                && got.iter().all(|g| *g)
            {
                *out = got;
                return Ok(());
            }
        }
        let found = self.find_sure(ids)?;
        out.extend(found.iter().map(Option::is_some));
        Ok(())
    }

    fn verify_batch(&self, ids: &[ObjId], via: Exec, out: &mut Vec<Verdict>) -> Result<()> {
        out.clear();
        self.limit(ids.len())?;
        let device = self.offered(Op::Verify, via)?;
        let mut verdicts = vec![Verdict::Missing; ids.len()];
        // Objects that wait for the device.
        let mut wait: Vec<(ObjId, Vec<u8>)> = Vec::new();
        let mut at: Vec<usize> = Vec::new();
        let ask = |wait: &mut Vec<(ObjId, Vec<u8>)>, at: &mut Vec<usize>, v: &mut [Verdict]| {
            let good = match self.offload.verify(wait) {
                Some(mut good) => {
                    self.confirm(wait, &mut good);
                    good
                }
                None => wait.iter().map(|(id, d)| ObjId::of(d) == *id).collect(),
            };
            for (i, g) in at.drain(..).zip(good) {
                v[i] = if g { Verdict::Good } else { Verdict::Bad };
            }
            wait.clear();
        };
        let mut waiting = 0;
        self.read_each(ids, &mut |i, found| {
            let Some((l, stored)) = found else {
                return Ok(());
            };
            verdicts[i] = Verdict::Bad;
            if !device {
                if check(&ids[i], l, stored).is_some() {
                    verdicts[i] = Verdict::Good;
                }
                return Ok(());
            }
            // Bytes that do not expand are bad with no device.
            if let Some(d) = pack::expand(l, stored) {
                waiting += d.len();
                wait.push((ids[i], d));
                at.push(i);
                if waiting > self.t.max_batch_bytes {
                    ask(&mut wait, &mut at, &mut verdicts);
                    waiting = 0;
                }
            }
            Ok(())
        })?;
        if !wait.is_empty() {
            ask(&mut wait, &mut at, &mut verdicts);
        }
        // One wrong read is no damage.
        let bad: Vec<usize> = (0..ids.len())
            .filter(|i| verdicts[*i] == Verdict::Bad)
            .collect();
        if !bad.is_empty() {
            let again: Vec<ObjId> = bad.iter().map(|i| ids[*i]).collect();
            self.read_each(&again, &mut |n, found| {
                if found.is_some_and(|(l, stored)| check(&again[n], l, stored).is_some()) {
                    verdicts[bad[n]] = Verdict::Good;
                }
                Ok(())
            })?;
        }
        *out = verdicts;
        Ok(())
    }

    fn cut(&self, data: &[u8], p: ChunkParams, via: Exec, out: &mut Vec<ChunkRef>) -> Result<()> {
        out.clear();
        let device = self.offered(Op::Chunk, via)?;
        // Outside these sizes the cutter panics.
        if !(v2020::MINIMUM_MIN..=v2020::MINIMUM_MAX).contains(&p.min)
            || !(v2020::AVERAGE_MIN..=v2020::AVERAGE_MAX).contains(&p.avg)
            || !(v2020::MAXIMUM_MIN..=v2020::MAXIMUM_MAX).contains(&p.max)
            || p.min > p.avg
            || p.avg > p.max
        {
            return err(ErrorKind::Unsupported, "chunk");
        }
        // A cut depends only on the bytes after the cut before it. So the
        // host can do one chunk again.
        let host = |off: usize| {
            let rest = &data[off..];
            let c = v2020::FastCDC::new(rest, p.min, p.avg, p.max).next();
            c.map(|c| ChunkRef {
                off: off as u64,
                len: c.length as u32,
                id: ObjId::of(&rest[..c.length]),
            })
        };
        if device && let Some(got) = self.offload.cut(data, p) {
            let look = self.offload.sample(got.len());
            if look
                .into_iter()
                .all(|i| host(got[i].off as usize) == Some(got[i]))
            {
                *out = got;
                return Ok(());
            }
        }
        let mut off = 0;
        while let Some(c) = host(off) {
            off += c.len as usize;
            out.push(c);
            if off == data.len() {
                break;
            }
        }
        Ok(())
    }

    fn scan(&self, after: Option<&[u8]>, limit: usize) -> Result<Page<ObjId>> {
        let after = match after {
            None => None,
            Some(t) => match t.try_into() {
                Ok(id) => Some(ObjId(id)),
                Err(_) => return err(ErrorKind::Unsupported, "scan"),
            },
        };
        let limit = limit.clamp(1, self.t.max_batch_items);
        // A damaged pack hides ids, so the list is not right.
        while !self.state().damaged.is_empty() {
            if !self.heal_now()? {
                return Err(corrupt("a pack is damaged"));
            }
        }
        let runs = {
            let st = self.state();
            // One page needs no more than this of the map.
            let from = after.map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded);
            let mem = st.mem.range((from, std::ops::Bound::Unbounded));
            let mem = mem.take(limit + 1).map(|(id, l)| (*id, *l)).collect();
            let mut runs = st.runs.clone();
            runs.push(Arc::new(Run::Mem(mem)));
            runs
        };
        let mut all = Merge::new(&runs, after)?;
        let mut items = Vec::new();
        while items.len() < limit {
            match all.next()? {
                Some((id, _)) => items.push(id),
                None => return Ok(Page { items, next: None }),
            }
        }
        let next = match all.next()? {
            Some(_) => items.last().map(|id| id.0.to_vec()),
            None => None,
        };
        Ok(Page { items, next })
    }

    fn barrier(&self, ep: Epoch) -> Result<()> {
        self.check(ep)?;
        self.flush()
    }

    fn gc_begin(&self, ep: Epoch) -> Result<GcId> {
        self.begin(ep)
    }

    fn gc_feed(&self, ep: Epoch, gc: GcId, sorted_live: &[ObjId]) -> Result<()> {
        self.limit(sorted_live.len())?;
        self.feed(ep, gc, sorted_live)
    }

    fn gc_finish(&self, ep: Epoch, gc: GcId, pace: GcPace, via: Exec) -> Result<GcReport> {
        let device = self.offered(Op::Sweep, via)?;
        let report = self.finish(ep, gc, pace, device)?;
        let copied = report.copied_bytes;
        self.world.meter().add(names::GC_COPY_BYTES, copied);
        Ok(report)
    }
}

/// A builder for a run of at most `most` entries.
pub fn builder(e: &HostEngine, most: u64) -> Builder {
    Builder::new(&e.scratch, e.t.index_in_ram, most)
}
