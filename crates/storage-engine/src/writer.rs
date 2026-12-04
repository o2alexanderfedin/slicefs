//! A writer: it stores objects, and publishes a tag or commits to a branch.
//!
//! - A put adds an object to the open pack in RAM, or it is a hit: the object
//!   is in a pack that is there. A hit notes its pack, under the lock that also
//!   answers a round of the collector.
//! - A pack name is sent one time. After an unclear answer the pack gets a new
//!   number.
//! - Each put belongs to a generation. A commit starts a new one, and when it
//!   worked, the older ones need no protection of their own any more.
//!
//! The caller calls [`Writer::renew`] each [`crate::Tuning::renew`], also while
//! other calls run. No thread is made here.

use crate::error::{Error, Result, bad, corrupt};
use crate::index::Index;
use crate::pack::{self, ENTRY, Loc, TAIL, object_id};
use crate::reader::{Places, read_located};
use crate::record::{Branch, Commit, Gc, Lease, MARKS};
use crate::store::{Store, key_of};
use object_core::ObjectId;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use storage::{ErrorKind, Listed, PackName, Space, TempScratch, Version, WriterId, swap_sure};

/// The value that the lease is in.
#[allow(clippy::large_enum_variant, reason = "a writer has one of them")]
enum Place {
    Lease,
    /// The record of a branch without its lease.
    Branch(Branch),
}

struct Held {
    lease: Lease,
    place: Place,
    version: Version,
    /// Another one ended the lease.
    lost: bool,
    /// The last swap has an unknown result, so the value is read first.
    unsure: bool,
    /// A tag that has an unknown result.
    pending: Option<Commit>,
}

struct State {
    index: Index,
    /// The packs of the index.
    packs: Vec<PackName>,
    /// Packs that give no hits, and the list of packs that they are older than.
    excluded: HashMap<PackName, u64>,
    /// Counts the lists of packs.
    lists: u64,
    /// The last state of the collector that this writer saw: its counter and
    /// its round.
    gc_seq: u64,
    round: u64,
    condemned: HashSet<PackName>,
    generation: u64,
    /// The packs of hits, by generation.
    hits: BTreeMap<u64, BTreeSet<PackName>>,
    /// The first generation that the lease protects for sure. A commit that is
    /// on its way protects no older one any more.
    keep: u64,
    /// The own packs that can have unpublished data, and their generation.
    own: BTreeMap<u64, (u64, PackName)>,
    /// The generations of streams that run.
    streams: BTreeMap<u64, usize>,
    /// The number of the next pack, and those that are being written.
    next: u64,
    writing: BTreeSet<u64>,
    /// The objects that no written pack has.
    fresh: HashSet<ObjectId>,
    /// The packs of the last commit.
    base: BTreeSet<PackName>,
}

/// The open pack.
#[derive(Default)]
struct Open {
    data: Vec<u8>,
    entries: Vec<(ObjectId, Loc)>,
}

/// A writer.
pub struct Writer {
    store: Store,
    id: WriterId,
    /// The key of the lease or of the branch.
    key: String,
    /// Lock order: `open`, then `held`, then `state`.
    open: Mutex<Open>,
    held: Mutex<Held>,
    state: Mutex<State>,
}

impl Places for Writer {
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        let st = self.state();
        let found = st.index.find(id)?;
        Ok(found.map(|l| (st.packs[l.pack as usize], l)))
    }

    fn relocate(&self, _gone: &[PackName]) -> Result<bool> {
        // The collector may have moved them: the list shows the new packs.
        self.refresh()?;
        Ok(true)
    }

    fn lost(&self, id: &ObjectId) -> Error {
        Error::Missing(*id)
    }
}

/// A stream that is being written: a commit of another thread keeps what it
/// put.
pub struct Stream<'a> {
    w: &'a Writer,
    generation: u64,
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        let mut st = self.w.state();
        if let Some(n) = st.streams.get_mut(&self.generation) {
            *n -= 1;
            if *n == 0 {
                st.streams.remove(&self.generation);
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    /// The packs that must stay when the collector has condemned them.
    fn saved(&self, id: WriterId, keep: u64) -> Vec<PackName> {
        let hit = |p: &PackName| self.hits.range(keep..).any(|(_, h)| h.contains(p));
        let own = |p: &PackName| {
            p.writer == id
                && (p.num >= self.next || self.own.get(&p.num).is_some_and(|o| o.0 >= keep))
        };
        let all = self.condemned.iter().filter(|p| hit(p) || own(p));
        all.copied().collect()
    }

    /// The first own pack that can have unpublished data.
    fn floor(&self, keep: u64) -> u64 {
        let kept = self.own.iter().find(|(_, o)| o.0 >= keep);
        let first = [kept.map(|(n, _)| *n), self.writing.first().copied()];
        first.into_iter().flatten().fold(self.next, u64::min)
    }

    /// The first generation that needs protection when `cut` was the last one
    /// of a commit.
    fn keep_from(&self, cut: u64) -> u64 {
        let stream = self.streams.keys().next().copied();
        stream.unwrap_or(u64::MAX).min(cut + 1)
    }

    /// Notes what the collector says.
    fn see(&mut self, gc: &Gc) {
        // A renewal that read before another one must not go back.
        if gc.seq < self.gc_seq {
            return;
        }
        self.gc_seq = gc.seq;
        let now = self.lists;
        for p in gc.condemned.iter().chain(&gc.doomed) {
            self.excluded.insert(*p, now);
        }
        self.round = gc.round;
        self.condemned = gc.condemned.iter().copied().collect();
    }

    /// The object is there for a commit of this writer. Notes the hit.
    fn hit(&mut self, id: &ObjectId) -> Result<bool> {
        if self.fresh.contains(id) {
            return Ok(true);
        }
        let Some(l) = self.index.find(id)? else {
            return Ok(false);
        };
        let pack = self.packs[l.pack as usize];
        // A pack with a hit that still counts is saved in each round.
        if self.excluded.contains_key(&pack) && !self.noted(&pack) {
            return Ok(false);
        }
        self.hits.entry(self.generation).or_default().insert(pack);
        Ok(true)
    }

    /// The pack has data of this writer that no commit covers.
    fn noted(&self, pack: &PackName) -> bool {
        let own = |o: &(u64, PackName)| o.1 == *pack && o.0 >= self.keep;
        let hits = self.hits.range(self.keep..);
        hits.into_iter().any(|(_, h)| h.contains(pack)) || self.own.get(&pack.num).is_some_and(own)
    }

    /// Adds a pack to the index.
    fn add(&mut self, name: PackName, entries: &[(ObjectId, Loc)]) -> Result<()> {
        let pack = self.packs.len() as u64;
        self.packs.push(name);
        for (id, l) in entries {
            self.index.add(*id, Loc { pack, ..*l })?;
        }
        Ok(())
    }
}

impl Writer {
    /// A writer of tags. It reads the tables of all packs, to find hits.
    pub fn open(store: &Store) -> Result<Writer> {
        let id = WriterId(store.random()?);
        let lease = Lease {
            id,
            ..Lease::default()
        };
        let key = id.to_string();
        let version = swap_sure(&*store.values, Space::Lease, &key, None, &lease.to_bytes())?;
        let w = Self::new(store, id, key, lease, Place::Lease, version);
        // Only after the lease is there: see A7 of the protocol.
        w.refresh()?;
        Ok(w)
    }

    /// A writer that looks for no hits.
    pub(crate) fn open_bare(store: &Store) -> Result<Writer> {
        let id = WriterId(store.random()?);
        let lease = Lease {
            id,
            ..Lease::default()
        };
        let key = id.to_string();
        let new = lease.to_bytes();
        let version = swap_sure(&*store.values, Space::Lease, &key, None, &new)?;
        Ok(Self::new(store, id, key, lease, Place::Lease, version))
    }

    /// The writer of a branch, which it makes when it is not there. Waits for
    /// the time of `expire` when another writer has it: BranchBusy when that
    /// one is alive, else this one takes over.
    ///
    /// `before` gets the last writer of the branch and the id of the new one,
    /// before the branch is taken. See [`crate::BranchLog`].
    pub fn open_branch(
        store: &Store,
        name: &str,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
    ) -> Result<Writer> {
        let key = key_of(name)?;
        let id = WriterId(store.random()?);
        // A marker under the own id: a collector that reads the lease of a
        // writer of packs finds the branch, also when no list shows it.
        let marker = Lease {
            id,
            branch: Some(key.clone()),
            ..Lease::default()
        };
        let values = &*store.values;
        swap_sure(
            values,
            Space::Lease,
            &id.to_string(),
            None,
            &marker.to_bytes(),
        )?;
        let taken = Self::take_branch(store, &key, id, before);
        if taken.is_err() {
            // It ends by itself when this fails too.
            let _ = store.again(|| values.remove(Space::Lease, &id.to_string()));
        }
        let (record, version) = taken?;
        let lease = record.lease.clone().unwrap_or_default();
        let base = record.head.iter().flat_map(|h| &h.packs).copied().collect();
        let place = Place::Branch(record);
        let w = Self::new(store, id, key, lease, place, version);
        w.state().base = base;
        w.refresh()?;
        Ok(w)
    }

    fn take_branch(
        store: &Store,
        key: &str,
        id: WriterId,
        before: &mut dyn FnMut(WriterId, WriterId) -> Result<()>,
    ) -> Result<(Branch, Version)> {
        let key = key.to_string();
        let taken = loop {
            let (old, version) = match store.get_branch(&key)? {
                None => (Branch::default(), None),
                Some((None, _)) => return Err(Error::NameTaken),
                Some((Some(b), v)) => (b, Some(v)),
            };
            if let Some(l) = &old.lease {
                let v = version.as_ref().expect("a lease has a version");
                if !dead(store, Space::Branch, &key, v)? {
                    return Err(Error::BranchBusy);
                }
                finish_tag(store, l)?;
            }
            before(old.last, id)?;
            let lease = Lease {
                id,
                ..Lease::default()
            };
            let new = Branch {
                last: id,
                lease: Some(lease),
                ..old
            };
            let swap = swap_sure(
                &*store.values,
                Space::Branch,
                &key,
                version.as_ref(),
                &new.to_bytes(),
            );
            match swap {
                Ok(v) => break (new, v),
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e.into()),
            }
        };
        Ok(taken)
    }

    fn new(
        store: &Store,
        id: WriterId,
        key: String,
        lease: Lease,
        place: Place,
        version: Version,
    ) -> Writer {
        Writer {
            store: store.clone(),
            id,
            key,
            open: Mutex::default(),
            held: Mutex::new(Held {
                lease,
                place,
                version,
                lost: false,
                unsure: false,
                pending: None,
            }),
            state: Mutex::new(State {
                index: new_index(store),
                packs: Vec::new(),
                excluded: HashMap::new(),
                lists: 0,
                gc_seq: 0,
                round: 0,
                condemned: HashSet::new(),
                generation: 1,
                hits: BTreeMap::new(),
                keep: 0,
                own: BTreeMap::new(),
                streams: BTreeMap::new(),
                next: 0,
                writing: BTreeSet::new(),
                fresh: HashSet::new(),
                base: BTreeSet::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// The id of this writer.
    pub fn id(&self) -> WriterId {
        self.id
    }

    /// The head of the branch that this writer has.
    pub fn head(&self) -> Option<Commit> {
        match &lock(&self.held).place {
            Place::Branch(b) => b.head.clone(),
            Place::Lease => None,
        }
    }

    /// Lists all packs again and reads their tables. A long writer calls it
    /// from time to time, to find what others stored.
    pub fn refresh(&self) -> Result<()> {
        let list = {
            let mut st = self.state();
            st.lists += 1;
            st.lists
        };
        let gc = self.store.gc_state()?.map_or(Gc::default(), |(g, _)| g);
        let mut names = Vec::new();
        self.store.packs.each(&mut |l: Listed| {
            // What is not durable for sure gives no hit, see `SharedDir`.
            if l.sure {
                names.push(l.name);
            }
            Ok(())
        })?;
        // An object can have a copy in a pack that stays.
        {
            let st = self.state();
            let named: HashSet<&PackName> = gc.condemned.iter().chain(&gc.doomed).collect();
            names.retain(|n| !named.contains(n) || st.noted(n));
        }
        let mut index = new_index(&self.store);
        let mut packs: Vec<PackName> = Vec::new();
        self.store.tables(&names, &mut |name, table| {
            // A pack that does not read gives no hits.
            for (id, l) in table.unwrap_or_default() {
                let pack = packs.len() as u64;
                index.add(id, Loc { pack, ..l })?;
            }
            packs.push(name);
            Ok(())
        })?;
        let mut st = self.state();
        // Own packs that came during the list.
        let late: Vec<PackName> = st.own.values().map(|o| o.1).collect();
        for p in late {
            if !packs.contains(&p) {
                for (id, l) in self.store.table(p)?.unwrap_or_default() {
                    let pack = packs.len() as u64;
                    index.add(id, Loc { pack, ..l })?;
                }
                packs.push(p);
            }
        }
        // The packs that a later answer of the collector named stay out.
        st.excluded.retain(|_, seen| *seen >= list);
        for p in gc.condemned.iter().chain(&gc.doomed) {
            st.excluded.insert(*p, list);
        }
        st.index = index;
        st.packs = packs;
        Ok(())
    }

    /// Starts a stream: what is put until the end of it stays also when another
    /// thread commits.
    pub fn stream(&self) -> Stream<'_> {
        let mut st = self.state();
        let generation = st.generation;
        *st.streams.entry(generation).or_default() += 1;
        Stream {
            w: self,
            generation,
        }
    }

    /// Stores an object. It is durable after a publish or a commit.
    pub fn put(&self, data: &[u8]) -> Result<ObjectId> {
        if data.len() > self.store.t.max_object {
            return Err(bad("the object is too long"));
        }
        let id = object_id(data);
        if self.state().hit(&id)? {
            return Ok(id);
        }
        let z = pack::compress(data);
        let (stored, kind) = match &z {
            Some(z) => (z.as_slice(), 1),
            None => (data, 0),
        };
        self.store_new(id, stored, data.len() as u32, kind, true)?;
        Ok(id)
    }

    /// Stores an object that has references. Each of them must be there: it
    /// was put by this writer, or it is in a pack that gives hits.
    pub fn put_node(&self, data: &[u8], refs: &[(ObjectId, u8)]) -> Result<ObjectId> {
        for (id, _) in refs {
            self.pin(id)?;
        }
        self.put(data)
    }

    /// Makes an object that is in the store a part of the next commit, as a put
    /// of its bytes does. Missing when it is not there. An object that has
    /// references must be a part of the head that the next commit replaces, or
    /// of a commit that a hold keeps: this looks at the object only.
    pub fn pin(&self, id: &ObjectId) -> Result<()> {
        for again in [true, false] {
            if self.state().hit(id)? {
                return Ok(());
            }
            if again {
                // The collector may have moved it.
                self.refresh()?;
            }
        }
        Err(Error::Missing(*id))
    }

    /// Reads one object that this writer put, or that a pack in its index has.
    pub fn get(&self, id: &ObjectId) -> Result<Vec<u8>> {
        let mut got = self.get_many(std::slice::from_ref(id))?;
        got.pop().ok_or(Error::Missing(*id))
    }

    /// Reads objects, in the order of the ids. The caller bounds the bytes.
    /// An object can be in the open pack, in a pack of this writer, or in a
    /// pack that the index knows. An object that no known pack has is Missing.
    /// No lock is held during a read of the backend.
    pub fn get_many(&self, ids: &[ObjectId]) -> Result<Vec<Vec<u8>>> {
        let mut out: Vec<Option<Vec<u8>>> = vec![None; ids.len()];
        // The open pack first, and under its lock only. An object that is not
        // in it was sealed before this look, so the index has it.
        {
            let open = lock(&self.open);
            if !open.entries.is_empty() {
                let mut want: HashMap<&ObjectId, Vec<usize>> = HashMap::new();
                for (i, id) in ids.iter().enumerate() {
                    want.entry(id).or_default().push(i);
                }
                for (id, l) in &open.entries {
                    let Some(at) = want.get(id) else { continue };
                    let from = l.off as usize;
                    let stored = open.data.get(from..from + l.stored as usize);
                    let data = stored.and_then(|s| pack::check(id, l, s));
                    let data = data.ok_or_else(|| corrupt(format_args!("object {}", id.to_hex())))?;
                    for i in at {
                        out[*i] = Some(data.clone());
                    }
                }
            }
        }
        let rest: Vec<usize> = (0..ids.len()).filter(|i| out[*i].is_none()).collect();
        if !rest.is_empty() {
            let wanted: Vec<ObjectId> = rest.iter().map(|i| ids[*i]).collect();
            let got = read_located(&self.store, self, &wanted)?;
            for (i, data) in rest.into_iter().zip(got) {
                out[i] = Some(data);
            }
        }
        Ok(out.into_iter().flatten().collect())
    }

    /// The object is in the open pack or in a pack of the index. No read of
    /// the backend, and no note of a hit.
    pub fn contains(&self, id: &ObjectId) -> Result<bool> {
        let st = self.state();
        Ok(st.fresh.contains(id) || st.index.find(id)?.is_some())
    }

    /// Adds stored bytes to the open pack.
    pub(crate) fn store_new(
        &self,
        id: ObjectId,
        stored: &[u8],
        raw: u32,
        kind: u8,
        dedup: bool,
    ) -> Result<()> {
        let mut open = lock(&self.open);
        // Another thread can have put it.
        if dedup && self.state().hit(&id)? {
            return Ok(());
        }
        let t = &self.store.t;
        let most = (t.pack_bytes as u64).min(self.store.packs.max_pack()) as usize;
        let with = |o: &Open| o.data.len() + stored.len() + (o.entries.len() + 1) * ENTRY + TAIL;
        if !open.entries.is_empty() && (with(&open) > most || open.entries.len() >= t.pack_objects)
        {
            self.seal(&mut open)?;
        }
        let loc = Loc {
            pack: 0,
            off: open.data.len() as u32,
            stored: stored.len() as u32,
            raw,
            kind,
        };
        open.data.extend_from_slice(stored);
        open.entries.push((id, loc));
        self.state().fresh.insert(id);
        Ok(())
    }

    /// Writes the open pack. After an error it stays, with no table.
    fn seal(&self, open: &mut Open) -> Result<()> {
        if open.entries.is_empty() {
            return Ok(());
        }
        let objects = open.data.len();
        pack::seal(&mut open.data, &open.entries);
        let len = open.data.len() as u64;
        let mut done = Err(Error::LeaseLost);
        // After an unclear answer the same bytes go out under a new number.
        for _ in 0..4 {
            let num = {
                let mut st = self.state();
                let num = st.next;
                st.next += 1;
                st.writing.insert(num);
                num
            };
            let name = PackName {
                writer: self.id,
                num,
                len,
            };
            let wrote = self.store.packs.write(name, &open.data);
            let mut st = self.state();
            st.writing.remove(&num);
            match wrote {
                Ok(()) => {
                    let generation = st.generation;
                    st.own.insert(num, (generation, name));
                    st.add(name, &open.entries)?;
                    for (id, _) in &open.entries {
                        st.fresh.remove(id);
                    }
                    open.data.clear();
                    open.entries.clear();
                    return Ok(());
                }
                Err(e) if unclear(e.kind) => done = Err(e.into()),
                Err(e) => {
                    done = Err(e.into());
                    break;
                }
            }
            drop(st);
            self.store.clock.sleep(Duration::from_millis(20));
        }
        open.data.truncate(objects);
        done
    }

    /// The packs that were written and that no commit covers.
    pub(crate) fn own_packs(&self) -> Vec<PackName> {
        self.state().own.values().map(|o| o.1).collect()
    }

    /// After Ok each earlier put is in a durable pack.
    pub fn flush(&self) -> Result<()> {
        self.seal(&mut lock(&self.open))
    }

    /// Renews the lease, and answers the collector.
    pub fn renew(&self) -> Result<()> {
        let gc = self.store.gc_state()?.map(|(g, _)| g);
        let mut held = lock(&self.held);
        self.sync(&mut held)?;
        {
            let mut st = self.state();
            if let Some(gc) = &gc {
                st.see(gc);
            }
            held.lease.saw = st.round;
            held.lease.saved = st.saved(self.id, 0);
            held.lease.floor = st.floor(0);
        }
        self.swap(&mut held)
    }

    /// Keeps a commit until this writer ends. NotFound when it is not the one
    /// of the tag any more.
    pub fn hold(&self, tag: &str) -> Result<Commit> {
        let commit = self.store.tag(tag)?;
        let mut held = lock(&self.held);
        self.sync(&mut held)?;
        held.lease.holds.push(commit.clone());
        self.swap(&mut held)?;
        drop(held);
        // Only now the collector keeps it for sure, when it is still there.
        match self.store.tag(tag)? == commit {
            true => Ok(commit),
            false => Err(Error::NotFound),
        }
    }

    /// Reads the value again after a swap with an unknown result.
    fn sync(&self, held: &mut Held) -> Result<()> {
        if held.lost {
            return Err(Error::LeaseLost);
        }
        if !held.unsure {
            return Ok(());
        }
        let (lease, version) = match &mut held.place {
            Place::Lease => match self.store.get(Space::Lease, &self.key)? {
                Some((v, version)) => (Lease::from_bytes(&v)?, version),
                None => (None, held.version.clone()),
            },
            Place::Branch(b) => match self.store.get_branch(&self.key)? {
                Some((Some(now), version)) => {
                    // So a commit that worked after all is seen.
                    *b = now;
                    (b.lease.clone(), version)
                }
                _ => (None, held.version.clone()),
            },
        };
        match lease.filter(|l| l.id == self.id) {
            Some(l) => {
                held.lease = l;
                held.version = version;
                held.unsure = false;
                Ok(())
            }
            None => {
                held.lost = true;
                Err(Error::LeaseLost)
            }
        }
    }

    /// Swaps the lease in.
    fn swap(&self, held: &mut Held) -> Result<()> {
        held.lease.seq += 1;
        let (space, new) = match &mut held.place {
            Place::Lease => (Space::Lease, held.lease.to_bytes()),
            Place::Branch(b) => {
                b.lease = Some(held.lease.clone());
                (Space::Branch, b.to_bytes())
            }
        };
        let values = &*self.store.values;
        match swap_sure(values, space, &self.key, Some(&held.version), &new) {
            Ok(v) => {
                held.version = v;
                Ok(())
            }
            Err(e) if e.kind == ErrorKind::CasConflict => {
                held.lost = true;
                Err(Error::LeaseLost)
            }
            Err(e) => {
                held.unsure = true;
                Err(e.into())
            }
        }
    }

    /// Ends the generation, makes its data durable, and proves that the root
    /// is there. Gives the generation and the packs of the new commit.
    fn prepare(&self, root: &ObjectId) -> Result<(u64, Vec<PackName>)> {
        self.pin(root)?;
        let cut = {
            let mut st = self.state();
            st.generation += 1;
            st.generation - 1
        };
        self.flush()?;
        // The packs that the collector named can be gone by now.
        let (mut packs, old) = {
            let st = self.state();
            let mut all = st.base.clone();
            all.extend(st.hits.values().flatten());
            all.extend(st.own.values().map(|o| o.1));
            let named = |p: &&PackName| st.excluded.contains_key(p);
            let old: Vec<PackName> = all.iter().filter(named).copied().collect();
            (all, old)
        };
        for p in old {
            // The collector knows nothing of hits that are not published, so a
            // pack that this writer still needs stays.
            if self.state().noted(&p) {
                continue;
            }
            match self.store.moved(p)? {
                // All that the last commit needs of it is in the others.
                Some(to) => {
                    packs.extend(to);
                    packs.remove(&p);
                }
                // A pack with no live object goes with no record. A read is
                // sure that it is gone, a list is not.
                None if self.store.table(p)?.is_none() => {
                    packs.remove(&p);
                }
                None => {}
            }
        }
        Ok((cut, packs.into_iter().collect()))
    }

    /// The commit worked: the older generations need nothing any more.
    fn published(&self, cut: u64) -> MutexGuard<'_, State> {
        let mut st = self.state();
        let keep = st.keep_from(cut);
        st.hits = st.hits.split_off(&keep);
        st.own.retain(|_, o| o.0 >= keep);
        st
    }

    /// Publishes a tag. Each tag is made one time. It covers all puts that
    /// ended before, but those of a [`Stream`] that still runs.
    pub fn publish(&self, tag: &str, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        let key = key_of(tag)?;
        {
            let mut held = lock(&self.held);
            if let Some(done) = self.finish_pending(&mut held)? {
                let same = done.root == root && done.kind == kind && done.note == note;
                let this = same && held_key(&held) == key;
                let ended = self.end_tag(&mut held);
                if this {
                    // The tag is there. When the lease is lost, the next call
                    // says so.
                    return Ok(done);
                }
                ended?;
            }
        }
        let (cut, packs) = self.prepare(&root)?;
        let commit = Commit {
            mark: self.store.random()?,
            number: 1,
            root,
            kind,
            note: note.to_vec(),
            cover: None,
            packs,
        };
        let mut held = lock(&self.held);
        self.sync(&mut held)?;
        held.lease.committing = Some((key.clone(), commit.clone()));
        if let Err(e) = self.swap(&mut held) {
            // Nobody can see a tag. After a swap that worked all the same, the
            // next call finishes it.
            return Err(self.unfinished(&mut held, e, &commit));
        }
        if let Err(e) = self.store.create_tag(&key, &commit) {
            if matches!(e, Error::NameTaken) {
                self.end_tag(&mut held)?;
                return Err(e);
            }
            return Err(self.unfinished(&mut held, e, &commit));
        }
        // The writer of a branch has data that only its next commit needs.
        if matches!(held.place, Place::Lease) {
            drop(self.published(cut));
        }
        // The tag is there. When this fails, the next call says so.
        let _ = self.end_tag(&mut held);
        Ok(commit)
    }

    fn unfinished(&self, held: &mut Held, e: Error, commit: &Commit) -> Error {
        match e {
            Error::Store(e) => {
                held.pending = Some(commit.clone());
                Error::Unfinished(e)
            }
            e => e,
        }
    }

    /// Finishes a tag with an unknown result. Gives its commit when it is
    /// published.
    fn finish_pending(&self, held: &mut Held) -> Result<Option<Commit>> {
        let Some(commit) = held.pending.clone() else {
            return Ok(None);
        };
        self.sync(held)?;
        let mine = held.lease.committing.clone();
        let Some((key, c)) = mine.filter(|(_, c)| c.mark == commit.mark) else {
            // The first swap did not work, and it never will.
            held.pending = None;
            held.lease.committing = None;
            return Ok(None);
        };
        match self.store.create_tag(&key, &c) {
            Ok(()) => {
                held.pending = None;
                Ok(Some(c))
            }
            Err(Error::NameTaken) => {
                held.pending = None;
                self.end_tag(held)?;
                Err(Error::NameTaken)
            }
            Err(Error::Store(e)) => Err(Error::Unfinished(e)),
            Err(e) => Err(e),
        }
    }

    /// The tag is there, or it is taken: the lease says nothing of it any more.
    fn end_tag(&self, held: &mut Held) -> Result<()> {
        held.lease.committing = None;
        {
            let st = self.state();
            held.lease.saved = st.saved(self.id, 0);
            held.lease.floor = st.floor(0);
        }
        self.swap(held)
    }

    /// Commits to the branch. Only this makes the new root visible, with one
    /// swap. It covers all puts that ended before, but those of a [`Stream`]
    /// that still runs.
    pub fn commit(&self, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        self.commit_at(root, kind, note, None)
    }

    /// The same, with the position of the journal that the commit covers.
    pub(crate) fn commit_at(
        &self,
        root: ObjectId,
        kind: u8,
        note: &[u8],
        cover: Option<(u128, u64)>,
    ) -> Result<Commit> {
        let (cut, packs) = self.prepare(&root)?;
        let mut held = lock(&self.held);
        let before = match (&held.place, held.unsure) {
            (Place::Branch(b), true) => Some(b.marks.last().copied()),
            (Place::Branch(_), false) => None,
            (Place::Lease, _) => return Err(bad("this writer has no branch")),
        };
        self.sync(&mut held)?;
        if let (Some(before), Place::Branch(b)) = (before, &held.place) {
            // An earlier call with an unknown result worked after all.
            let h = b.head.clone().filter(|h| Some(h.mark) != before);
            if let Some(h) =
                h.filter(|h| h.root == root && h.kind == kind && h.note == note && h.cover == cover)
            {
                drop(held);
                self.published(cut).base = h.packs.iter().copied().collect();
                return Ok(h);
            }
        }
        let mark = self.store.random()?;
        let old = match &held.place {
            Place::Branch(b) => b.clone(),
            Place::Lease => return Err(bad("this writer has no branch")),
        };
        let commit = Commit {
            mark,
            number: old.head.as_ref().map_or(0, |h| h.number) + 1,
            root,
            kind,
            note: note.to_vec(),
            cover,
            packs,
        };
        let mut marks = old.marks.clone();
        marks.push(mark);
        marks.drain(..marks.len().saturating_sub(MARKS));
        let lease = held.lease.clone();
        let before = {
            let mut st = self.state();
            let keep = st.keep_from(cut);
            held.lease.saved = st.saved(self.id, keep);
            held.lease.floor = st.floor(keep);
            // From now on a hit counts only when this lease saves its pack.
            std::mem::replace(&mut st.keep, keep)
        };
        held.place = Place::Branch(Branch {
            head: Some(commit.clone()),
            marks,
            ..old.clone()
        });
        match self.swap(&mut held) {
            Ok(()) => {
                drop(held);
                self.published(cut).base = commit.packs.iter().copied().collect();
                Ok(commit)
            }
            Err(e) => {
                // A swap that can still land keeps the stricter rule.
                if !held.unsure {
                    self.state().keep = before;
                }
                held.place = Place::Branch(old);
                held.lease = lease;
                match e {
                    Error::Store(e) if held.unsure => Err(Error::Unfinished(e)),
                    e => Err(e),
                }
            }
        }
    }

    /// Ends the writer. What it did not publish goes.
    pub fn close(self) -> Result<()> {
        let mut held = lock(&self.held);
        if self.finish_pending(&mut held)?.is_some() {
            held.lease.committing = None;
        }
        self.sync(&mut held)?;
        let (space, new) = match &held.place {
            Place::Lease => (Space::Lease, Vec::new()),
            Place::Branch(b) => {
                let free = Branch {
                    lease: None,
                    ..b.clone()
                };
                (Space::Branch, free.to_bytes())
            }
        };
        let values = &*self.store.values;
        match swap_sure(values, space, &self.key, Some(&held.version), &new) {
            Err(e) if e.kind == ErrorKind::CasConflict => return Err(Error::LeaseLost),
            r => r?,
        };
        // The lease of a writer of tags, or the marker of a branch writer.
        let own = self.id.to_string();
        self.store.again(|| values.remove(Space::Lease, &own))?;
        Ok(())
    }
}

fn held_key(held: &Held) -> &str {
    held.lease.committing.as_ref().map_or("", |(k, _)| k)
}

fn new_index(store: &Store) -> Index {
    let scratch = Arc::new(TempScratch::new(&store.scratch));
    Index::new(scratch, store.t.index_in_ram)
}

/// The request can have worked, or can work later.
fn unclear(k: ErrorKind) -> bool {
    matches!(
        k,
        ErrorKind::Ambiguous | ErrorKind::Transient | ErrorKind::TimedOut
    )
}

/// Waits until a value changes, or until its owner counts as dead.
fn dead(store: &Store, space: Space, key: &str, version: &Version) -> Result<bool> {
    let start = store.clock.now();
    while store.clock.now() - start < store.t.expire {
        store.clock.sleep(store.t.poll);
        match store.get(space, key)? {
            Some((_, v)) if v == *version => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// Finishes the tag that a dead writer started to publish.
pub(crate) fn finish_tag(store: &Store, lease: &Lease) -> Result<()> {
    let Some((key, commit)) = &lease.committing else {
        return Ok(());
    };
    match store.create_tag(key, commit) {
        // Another writer made it first: then this one publishes nothing.
        Err(Error::NameTaken) => Ok(()),
        r => r,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::GC_KEY;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use storage::{SharedDir, SharedPacks, Values};

    /// Values where the first read of the state of the collector waits for a
    /// word after it has read.
    struct Slow {
        inner: Arc<SharedDir>,
        hold: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    }

    impl Values for Slow {
        fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
            let got = Values::get(&*self.inner, space, key);
            if space == Space::Gc {
                let wait = self.hold.lock().unwrap().take();
                if let Some((read, go)) = wait {
                    read.send(()).unwrap();
                    go.recv().unwrap();
                }
            }
            got
        }
        fn swap(
            &self,
            space: Space,
            key: &str,
            expected: Option<&Version>,
            new: &[u8],
        ) -> storage::Result<Version> {
            Values::swap(&*self.inner, space, key, expected, new)
        }
        fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
            Values::remove(&*self.inner, space, key)
        }
        fn remove_if(&self, space: Space, key: &str, v: &Version) -> storage::Result<()> {
            self.inner.remove_if(space, key, v)
        }
        fn list(
            &self,
            space: Space,
            prefix: &str,
            after: Option<&str>,
            limit: usize,
        ) -> storage::Result<Vec<(String, u64)>> {
            Values::list(&*self.inner, space, prefix, after, limit)
        }
    }

    fn set_gc(s: &Store, gc: &Gc) {
        let old = s.get(Space::Gc, GC_KEY).unwrap().map(|(_, v)| v);
        let values = &*s.values;
        swap_sure(values, Space::Gc, GC_KEY, old.as_ref(), &gc.to_bytes()).unwrap();
    }

    /// Finding 3. A renewal that read an older state of the collector, and
    /// takes the lock after a newer renewal, moves the writer back. A pack that
    /// the newer round condemned and that the writer needs is not saved any more.
    #[test]
    fn a_slow_renewal_does_not_go_back() {
        let dir = tempfile::tempdir().unwrap();
        let d = Arc::new(SharedDir::open(dir.path()).unwrap());
        let slow = Arc::new(Slow {
            inner: d.clone(),
            hold: Mutex::default(),
        });
        let s = Store::new(d.clone(), slow.clone(), dir.path().join("scratch"));
        // Two dead packs.
        for data in [b"p", b"q"] {
            let w = Writer::open(&s).unwrap();
            w.put(data).unwrap();
            w.flush().unwrap();
            w.close().unwrap();
        }
        let packs: Vec<PackName> = {
            let mut all = Vec::new();
            SharedPacks::each(&*d, &mut |l| {
                all.push(l.name);
                Ok(())
            })
            .unwrap();
            all
        };
        let w = Writer::open(&s).unwrap();
        w.put(b"p").unwrap();
        w.put(b"q").unwrap();
        let state = |seq, round, p: PackName| Gc {
            owner: 1,
            seq,
            round,
            condemned: vec![p],
            doomed: Vec::new(),
            tombs: Vec::new(),
        };
        set_gc(&s, &state(5, 1, packs[0]));
        let (read, wait) = channel();
        let (go, gone) = channel();
        *slow.hold.lock().unwrap() = Some((read, gone));
        std::thread::scope(|sc| {
            let old = sc.spawn(|| w.renew());
            wait.recv().unwrap();
            // Round 2 condemns the other pack, and the writer says so.
            set_gc(&s, &state(6, 2, packs[1]));
            w.renew().unwrap();
            go.send(()).unwrap();
            old.join().unwrap().unwrap();
        });
        let (v, _) = s.get(Space::Lease, &w.id().to_string()).unwrap().unwrap();
        let lease = Lease::from_bytes(&v).unwrap().unwrap();
        assert_eq!(lease.saw, 2);
        assert!(lease.saved.contains(&packs[1]), "{:?}", lease.saved);
    }
}
