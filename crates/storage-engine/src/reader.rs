//! A reader of one commit. It stays at this commit, also when the branch
//! moves. It never lists the store: the commit names its packs, and a pack that
//! the collector deleted has a record that says where its objects are.
//!
//! A commit with a snapshot object (D-09) is read from that object: a node
//! from its node pages, any other object from its pack at the place that the
//! location table gives. The reader reads no pack table, but those of the
//! packs that a moved/ record names when a pack of the table is gone.

use crate::error::{Error, Result, corrupt};
use crate::fetch::{Fetched, Fetching};
use crate::index::Index;
use crate::pack::{Loc, check_into};
use crate::pack_list::commit_pack_vec;
use crate::record::{Commit, Lease};
use crate::snap_file::{SnapFile, SnapRead};
use crate::snapshot::{ROLE_SNAP, SnapshotReader};
use crate::store::Store;
use object_core::ObjectId;
use pools::PooledBuf;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, RwLock};
use storage::{ErrorKind, Listed, PackKey, PackName, SnapName, Space, TempScratch, Version, WriterId, swap_sure};

struct Known {
    index: Index,
    packs: Vec<PackName>,
    /// With a snapshot object: the packs of its table that are gone. Their
    /// objects are found in `index`, which has the tables of the packs that
    /// their moved/ records name.
    gone: HashSet<PackName>,
    /// #719: other places of objects whose copy was bad, at most
    /// [`MOST_OTHERS`].
    alt: HashMap<ObjectId, (PackName, Loc)>,
}

/// The most other places that a reader keeps. Past it, a read of such an
/// object reads the bad copy and looks again.
const MOST_OTHERS: usize = 4096;

/// The snapshot object of a commit.
struct Snap {
    store: Store,
    name: SnapName,
    /// Opened at the first lookup, so a reader that reads only its commit
    /// reads nothing of the object. The lock covers only the take of the
    /// `Arc`: a lookup reads with no lock held (#524).
    file: Mutex<Option<Arc<SnapFile>>>,
    /// Held only while the object opens, so that many first lookups make one
    /// open (one GET), not one each. A lookup of an open object never takes it.
    opening: Mutex<()>,
}

/// A store error of a snapshot object: Corrupt (or an object that is gone)
/// is the damage of a commit, as a pack read gives it.
fn damage(e: Error) -> Error {
    match e {
        Error::Store(s) if matches!(s.kind, ErrorKind::Corrupt | ErrorKind::NotFound) => corrupt(s),
        e => e,
    }
}

impl Snap {
    fn new(store: &Store, name: SnapName) -> Snap {
        Snap { store: store.clone(), name, file: Mutex::new(None), opening: Mutex::new(()) }
    }

    /// The open object; opens it when it is not open, or when it is still
    /// `bad` (the one that gave Corrupt).
    fn open(&self, bad: Option<&Arc<SnapFile>>) -> Result<Arc<SnapFile>> {
        let now = || lock(&self.file).clone().filter(|f| bad.is_none_or(|b| !Arc::ptr_eq(f, b)));
        if let Some(f) = now() {
            return Ok(f);
        }
        let _one = lock(&self.opening);
        // Another thread can have opened it while this one waited.
        if let Some(f) = now() {
            return Ok(f);
        }
        let f = Arc::new(SnapFile::open(&self.store, self.name).map_err(damage)?);
        // A pack-list object in the place of a snapshot object is damage.
        if f.reader.role() != ROLE_SNAP {
            return Err(corrupt(format_args!("the object {} is not a snapshot object", self.name)));
        }
        *lock(&self.file) = Some(Arc::clone(&f));
        Ok(f)
    }

    /// Calls `f` with the open object; opens it at the first call. One wrong
    /// read is no damage, as for a pack: after Corrupt the object is opened
    /// again (a new copy, with no kept pages) and `f` is called one more time.
    fn with<T>(&self, f: impl Fn(&SnapshotReader<SnapRead>) -> Result<T>) -> Result<T> {
        let file = self.open(None)?;
        match f(&file.reader).map_err(damage) {
            Err(Error::Corrupt(_)) => {
                let file = self.open(Some(&file))?;
                f(&file.reader).map_err(damage)
            }
            r => r,
        }
    }

    /// The kind and the bytes of a node, checked against its id.
    fn node(&self, id: &ObjectId) -> Result<Option<Vec<u8>>> {
        Ok(self.with(|o| o.node(id))?.map(|(_, b)| b))
    }

    /// The pack and the place of an object in the table. The pack comes from
    /// the dictionary page of its index: no list of all packs is in RAM.
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        self.with(|o| {
            let Some(loc) = o.place(id)? else {
                return Ok(None);
            };
            let (key, len) = o.pack(loc.pack as u32)?;
            Ok(Some((PackName { key: PackKey(key.0), len }, loc)))
        })
    }
}

/// The lease of a reader, which keeps the commit.
struct Hold {
    lease: Lease,
    version: Version,
    lost: bool,
    /// The flock of the lock file that proves this hold (`Store::lease_home`).
    own: Option<crate::liveness::LeaseLock>,
}

/// A reader of one commit.
pub struct Reader {
    store: Store,
    commit: Commit,
    known: RwLock<Known>,
    hold: Option<Mutex<Hold>>,
    /// Reads every pack, not one commit: an object that is not there is Missing.
    every: bool,
    /// The snapshot object of the commit, when it has one.
    snap: Option<Snap>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often a read looks for a pack that moved.
const LOOKS: usize = 8;

impl Reader {
    // Independent lookups share a consistent index and pack list. Relocation
    // and alternate-copy publication still replace state exclusively.
    fn known_read(&self) -> std::sync::RwLockReadGuard<'_, Known> {
        self.known.read().unwrap_or_else(|e| e.into_inner())
    }

    fn known_write(&self) -> std::sync::RwLockWriteGuard<'_, Known> {
        self.known.write().unwrap_or_else(|e| e.into_inner())
    }

    /// A reader of the commit of a tag. With `hold` the collector keeps the
    /// commit until the reader is closed, also when the tag is deleted; the
    /// caller calls [`Reader::renew`]. With no hold a long read can end with
    /// an error when the tag is deleted.
    pub fn open_tag(store: &Store, tag: &str, hold: bool) -> Result<Reader> {
        Self::open(store, hold, &|| store.tag(tag))
    }

    /// The same for the head that a branch has now.
    pub fn open_branch(store: &Store, branch: &str, hold: bool) -> Result<Reader> {
        Self::open(store, hold, &|| store.branch(branch))
    }

    /// A reader of every pack, with no hold. Only for a store where no
    /// collector runs: a collector can delete a pack under it. A read of an
    /// object that is in no pack is Missing.
    pub fn open_all(store: &Store) -> Result<Reader> {
        let mut packs = Vec::new();
        store.packs.each(&mut |l: Listed| {
            // What is not durable for sure gives no read, see `SharedDir`.
            if l.sure {
                packs.push(l.name);
            }
            Ok(())
        })?;
        let commit = Commit {
            mark: 0,
            number: 0,
            root: ObjectId([0; object_core::ID_LEN]),
            kind: 0,
            note: Vec::new(),
            cover: None,
            snap: None,
            list: None,
        };
        let mut r = Self::at_with(store, commit, None, Some(packs))?;
        r.every = true;
        Ok(r)
    }

    fn open(store: &Store, hold: bool, find: &dyn Fn() -> Result<Commit>) -> Result<Reader> {
        let commit = find()?;
        if !hold {
            return Self::at(store, commit, None);
        }
        let id = WriterId(store.random()?);
        // The flock is taken before the record is there: a collector of this
        // machine that can take it later knows that this process is dead.
        let (own, alive) = store.lease_proof(id).unzip();
        let mut lease = Lease {
            id,
            reader: true,
            holds: vec![commit],
            alive,
            ..Lease::default()
        };
        let key = id.to_string();
        let values = &*store.values;
        let mut version = swap_sure(values, Space::Lease, &key, None, &lease.to_bytes())?;
        // Only when the commit is still there, the collector keeps it for sure.
        loop {
            let now = find().map(|now| (now != lease.holds[0]).then_some(now));
            let moved = match now {
                Ok(None) => break,
                Ok(Some(now)) => {
                    // A branch moved on.
                    lease.holds = vec![now];
                    lease.seq += 1;
                    let new = lease.to_bytes();
                    swap_sure(values, Space::Lease, &key, Some(&version), &new).map_err(Error::from)
                }
                Err(e) => Err(e),
            };
            match moved {
                Ok(v) => version = v,
                Err(e) => {
                    // The lease ends by itself when this fails too.
                    if values.remove(Space::Lease, &key).is_ok()
                        && let Some(own) = own
                    {
                        own.remove();
                    }
                    return Err(e);
                }
            }
        }
        let commit = lease.holds[0].clone();
        let hold = Hold {
            lease,
            version,
            lost: false,
            own,
        };
        Self::at(store, commit, Some(Mutex::new(hold)))
    }

    fn at(store: &Store, commit: Commit, hold: Option<Mutex<Hold>>) -> Result<Reader> {
        Self::at_with(store, commit, hold, None)
    }

    /// A reader of `commit`. A plain commit reads the tables of its packs:
    /// those of `packs` when given, else those of its pack list (D-10).
    fn at_with(store: &Store, commit: Commit, hold: Option<Mutex<Hold>>, packs: Option<Vec<PackName>>) -> Result<Reader> {
        let scratch = Arc::new(TempScratch::new(&store.scratch));
        let snap = commit.snap.map(|name| Snap::new(store, name));
        let r = Reader {
            store: store.clone(),
            known: RwLock::new(Known {
                index: Index::new(scratch, store.t.index_in_ram, store.t.index_cache),
                packs: Vec::new(),
                gone: HashSet::new(),
                alt: HashMap::new(),
            }),
            commit,
            hold,
            every: false,
            snap,
        };
        // A reader of a snapshot object reads no pack table.
        if r.snap.is_none() {
            let packs = match packs {
                Some(p) => p,
                // The pack slots are O(packs) already (the index of a plain
                // reader); the list is read one page at a time.
                None => commit_pack_vec(store, &r.commit)?,
            };
            r.load(&mut r.known_write(), packs)?;
        }
        Ok(r)
    }

    /// The commit.
    pub fn commit(&self) -> &Commit {
        &self.commit
    }

    /// Reads the tables of packs, and of those that they moved to. One call
    /// reads a pack once. Each call reads all packs again: the newer place of
    /// an object counts, and another thread (or the records of another gone
    /// pack) can have followed the same records before (#542). True: a table
    /// was read.
    fn load(&self, known: &mut Known, mut names: Vec<PackName>) -> Result<bool> {
        let mut any = false;
        let mut seen = HashSet::new();
        // #719: the bad copies, added at the end where no other copy is.
        let mut skipped = Vec::new();
        while !names.is_empty() {
            names.retain(|n| seen.insert(*n));
            let mut gone = Vec::new();
            self.store.tables(&names, &mut |name, table| {
                match table {
                    Some(t) => {
                        any = true;
                        let pack = known.packs.len() as u64;
                        known.packs.push(name);
                        for (id, l) in t.entries {
                            if self.store.bad.has(&id, &name.key) {
                                skipped.push((id, Loc { pack, ..l }));
                            } else {
                                known.index.add(id, Loc { pack, ..l })?;
                            }
                        }
                    }
                    None => gone.push(name),
                }
                Ok(())
            })?;
            names = self.moved(&gone)?;
        }
        crate::writer::add_bad(&mut known.index, skipped)?;
        Ok(any)
    }

    fn moved(&self, gone: &[PackName]) -> Result<Vec<PackName>> {
        let mut out = Vec::new();
        for p in gone {
            out.extend(self.store.moved(*p)?.unwrap_or_default());
        }
        Ok(out)
    }

    /// Reads objects, in the order of the ids. The caller bounds the bytes.
    /// Near objects of one pack are one read of at most `read_bytes`, across
    /// gaps of at most `read_gap` each (no budget for the batch: this is not
    /// the READ path). An object that is not there is Corrupt: the commit
    /// needs it.
    pub fn get_many(&self, ids: &[ObjectId]) -> Result<Vec<Vec<u8>>> {
        self.get_many_with(ids, self.store.t.read_bytes, Gaps::Each).map(Fetched::into_vecs)
    }

    /// Reads objects into pooled buffers of the store, in the order of the
    /// ids: near objects of one pack are one read of at most `limit` stored
    /// bytes (an object larger than `limit` is a read of its own). The bytes
    /// between the objects that the reads also read are at most
    /// [`Tuning::read_gap`](crate::Tuning::read_gap) for the whole batch. So
    /// the batch reads and holds the stored bytes of its objects plus at most
    /// `read_gap`, and the decoded bytes of its kind 1 objects (with no bad
    /// read and no moved pack: a retry reads again). The reads of a batch go
    /// one after the other into one extent buffer. The caller bounds the
    /// bytes of the batch with `ids`. An object that is not there is Corrupt:
    /// the commit needs it.
    pub fn get_many_into(&self, ids: &[ObjectId], limit: u64) -> Result<Fetched> {
        self.get_many_with(ids, limit, Gaps::Batch)
    }

    fn get_many_with(&self, ids: &[ObjectId], limit: u64, gaps: Gaps) -> Result<Fetched> {
        match self.read_into(ids, limit, gaps) {
            // With no lease the collector could delete the commit: that is no
            // damage.
            Err(Error::Corrupt(_)) if !self.hold_alive()? => Err(Error::LeaseLost),
            r => r,
        }
    }

    /// Reads objects: a node of a snapshot object from the object (copied
    /// into one pooled buffer), the rest from the packs.
    fn read_into(&self, ids: &[ObjectId], limit: u64, gaps: Gaps) -> Result<Fetched> {
        let Some(snap) = &self.snap else {
            return read_located_into(&self.store, self, ids, limit, gaps);
        };
        let mut out = Fetching::new(ids.len());
        let mut nodes: Option<usize> = None;
        for (i, id) in ids.iter().enumerate() {
            let Some(node) = snap.node(id)? else {
                continue;
            };
            let b = *nodes.get_or_insert_with(|| out.push(self.store.buffers.take(node.len())));
            let buf = out.buf(b);
            let start = buf.len();
            buf.extend_from_slice(&node);
            out.set(i, b, start..start + node.len());
            out.counts.decoded_bytes += node.len() as u64;
        }
        let rest = out.missing();
        if !rest.is_empty() {
            let wanted: Vec<ObjectId> = rest.iter().map(|i| ids[*i]).collect();
            out.merge(&rest, read_located_into(&self.store, self, &wanted, limit, gaps)?);
        }
        Ok(out.done().expect("each id has its bytes"))
    }

    /// The bytes of the object before compression, as the table of its pack
    /// says, or `None` when no pack of the commit has it. No read of the data,
    /// so a caller can bound the bytes of a batch before it reads, and can tell
    /// an object that no pack has from one whose bytes are bad.
    pub fn len_of(&self, id: &ObjectId) -> Result<Option<u32>> {
        if let Some(snap) = &self.snap {
            return Ok(snap.place(id)?.map(|(_, l)| l.raw));
        }
        Ok(self.known_read().index.find(id)?.map(|l| l.raw))
    }

    /// The reader has a hold, and its lease is still there. False with no hold.
    pub(crate) fn holds(&self) -> Result<bool> {
        Ok(self.hold.is_some() && self.hold_alive()?)
    }

    /// The object is in one of the packs of the commit. No read of the data.
    pub(crate) fn has(&self, id: &ObjectId) -> Result<bool> {
        if let Some(snap) = &self.snap {
            return Ok(snap.place(id)?.is_some());
        }
        Ok(self.known_read().index.find(id)?.is_some())
    }

    /// The lease of the hold is still there. True with no hold: then nobody
    /// can tell.
    fn hold_alive(&self) -> Result<bool> {
        let Some(hold) = &self.hold else {
            return Ok(true);
        };
        let mut h = lock(hold);
        if h.lost {
            return Ok(false);
        }
        let key = h.lease.id.to_string();
        let alive = match self.store.get(Space::Lease, &key)? {
            Some((v, _)) => Lease::from_bytes(&v)?.is_some_and(|l| l.id == h.lease.id),
            None => false,
        };
        h.lost = !alive;
        Ok(alive)
    }

    fn lost(&self, id: &ObjectId) -> Error {
        match self.every {
            // No commit needs the object: it is just not there.
            true => Error::Missing(*id),
            false => corrupt(format_args!("object {} is in no pack", id.to_hex())),
        }
    }

    /// Reads one object.
    pub fn get(&self, id: &ObjectId) -> Result<Vec<u8>> {
        let mut got = self.get_many(std::slice::from_ref(id))?;
        got.pop().ok_or_else(|| self.lost(id))
    }

    /// Renews the hold.
    pub fn renew(&self) -> Result<()> {
        let Some(hold) = &self.hold else {
            return Ok(());
        };
        let mut h = lock(hold);
        if h.lost {
            return Err(Error::LeaseLost);
        }
        h.lease.seq += 1;
        let key = h.lease.id.to_string();
        let new = h.lease.to_bytes();
        match swap_sure(
            &*self.store.values,
            Space::Lease,
            &key,
            Some(&h.version),
            &new,
        ) {
            Ok(v) => {
                h.version = v;
                Ok(())
            }
            Err(e) if e.kind == ErrorKind::CasConflict => {
                // An unclear renewal before this one can have worked.
                match self.store.get(Space::Lease, &key)? {
                    Some((v, version)) => match Lease::from_bytes(&v)? {
                        Some(l) if l.id == h.lease.id => {
                            h.lease = l;
                            h.version = version;
                            Ok(())
                        }
                        _ => self.lost_hold(&mut h),
                    },
                    None => self.lost_hold(&mut h),
                }
            }
            Err(e) => Err(e.into()),
        }
    }

    fn lost_hold(&self, h: &mut Hold) -> Result<()> {
        h.lost = true;
        Err(Error::LeaseLost)
    }

    /// Ends the hold.
    pub fn close(self) -> Result<()> {
        self.release()
    }

    /// Ends the hold, and keeps the reader for reads (the commit stays
    /// readable until the collector frees it). A second call does nothing
    /// more. A front that shares the reader uses this, as it cannot give the
    /// reader away.
    pub fn release(&self) -> Result<()> {
        if let Some(hold) = &self.hold {
            let key = lock(hold).lease.id.to_string();
            self.store
                .again(|| self.store.values.remove(Space::Lease, &key))?;
            // The record is gone: the lock file goes too.
            if let Some(own) = lock(hold).own.take() {
                own.remove();
            }
        }
        Ok(())
    }
}

impl Places for Reader {
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>> {
        // #719: a place that [`Places::others`] found. Only a process that
        // knows a bad copy looks.
        if !self.store.bad.is_empty()
            && let Some(p) = self.known_read().alt.get(id)
        {
            return Ok(Some(*p));
        }
        if let Some(snap) = &self.snap {
            let Some((pack, loc)) = snap.place(id)? else {
                return Ok(None);
            };
            let known = self.known_read();
            if !known.gone.contains(&pack) {
                return Ok(Some((pack, loc)));
            }
            // The pack is gone: its moved/ record named the packs of `index`.
            let found = known.index.find(id)?;
            return Ok(found.map(|l| (known.packs[l.pack as usize], l)));
        }
        let known = self.known_read();
        let found = known.index.find(id)?;
        Ok(found.map(|l| (known.packs[l.pack as usize], l)))
    }

    fn relocate(&self, gone: &[PackName]) -> Result<bool> {
        let moved = self.moved(gone)?;
        let mut known = self.known_write();
        known.gone.extend(gone.iter().copied());
        self.load(&mut known, moved)
    }

    fn lost(&self, id: &ObjectId) -> Error {
        Reader::lost(self, id)
    }

    fn others(&self, ids: &[ObjectId]) -> Result<Vec<Option<(PackName, Loc)>>> {
        let bad = &self.store.bad;
        let usable = |p: &(PackName, Loc), id: &ObjectId| !bad.has(id, &p.0.key);
        // The index of a plain commit first: it can have another place.
        let mut found: Vec<Option<(PackName, Loc)>> = {
            let known = self.known_read();
            let mut found = Vec::new();
            for id in ids {
                let at = known.index.find(id)?.map(|l| (known.packs[l.pack as usize], l));
                found.push(at.filter(|p| usable(p, id)));
            }
            found
        };
        if found.iter().any(Option::is_none) {
            // One pass over the tables of all packs of the store.
            let mut names = Vec::new();
            self.store.packs.each(&mut |l: Listed| {
                if l.sure {
                    names.push(l.name);
                }
                Ok(())
            })?;
            let want: HashMap<ObjectId, Vec<usize>> = ids
                .iter()
                .enumerate()
                .filter(|(n, _)| found[*n].is_none())
                .fold(HashMap::new(), |mut m, (n, id)| {
                    m.entry(*id).or_default().push(n);
                    m
                });
            self.store.tables(&names, &mut |name, table| {
                for (id, l) in table.map(|t| t.entries).unwrap_or_default() {
                    if let Some(at) = want.get(&id)
                        && !bad.has(&id, &name.key)
                    {
                        for n in at {
                            found[*n].get_or_insert((name, l));
                        }
                    }
                }
                Ok(())
            })?;
        }
        // Later reads of these objects go to the new places.
        let mut known = self.known_write();
        for (id, p) in ids.iter().zip(&found) {
            if let Some(p) = p
                && (known.alt.len() < MOST_OTHERS || known.alt.contains_key(id))
            {
                known.alt.insert(*id, *p);
            }
        }
        Ok(found)
    }
}

/// Where the objects of a reader or of a writer are. A call of it does no read
/// of the backend that a writer would hold a lock for.
pub(crate) trait Places {
    /// The pack and the place of an object, or `None`.
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>>;
    /// The packs are gone: looks for their new places. False: no pack that
    /// they moved to is there.
    fn relocate(&self, gone: &[PackName]) -> Result<bool>;
    /// The error for an object that is in no pack.
    fn lost(&self, id: &ObjectId) -> Error;
    /// #719: the copies of these objects that a read found are bad (they are
    /// in [`Store::bad`]). Looks for a copy of each one that is not known to
    /// be bad, in one pass for all of them, and gives it (`None`: no other
    /// copy). Only a read that failed calls it.
    fn others(&self, ids: &[ObjectId]) -> Result<Vec<Option<(PackName, Loc)>>>;
}

/// How a batch read joins two objects of a pack across a gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gaps {
    /// The gaps of the whole batch are at most `read_gap` in all: a READ.
    Batch,
    /// Each gap is at most `read_gap`: `get_many`, with its own bound.
    Each,
}

/// Reads objects, in the order of the ids, into pooled buffers of the store.
/// The caller bounds the bytes. Near objects of one pack are one read of at
/// most `limit` stored bytes, a pack that moved is followed, and each object
/// is checked against its id. A read joins two objects across a gap of at
/// most `read_gap`; with [`Gaps::Batch`], only while the gaps of the whole
/// call stay at most `read_gap` in all, so the call reads the stored bytes of
/// its objects plus at most `read_gap` (with no retry: a bad read or a moved
/// pack reads again). The reads of a round go one after the other into one
/// extent buffer (a pooled buffer has the size of its class, so one buffer
/// for each read would hold far more). An object as it is (kind 0) is
/// checked in the extent buffer and stays there; a kind 1 object is
/// decompressed into the decode buffer of the round. No lock is held here:
/// `from` takes its own lock for the time of a look-up only.
pub(crate) fn read_located_into(
    store: &Store,
    from: &dyn Places,
    ids: &[ObjectId],
    limit: u64,
    gaps: Gaps,
) -> Result<Fetched> {
    let mut out = Fetching::new(ids.len());
    let mut todo: Vec<usize> = (0..ids.len()).collect();
    // #719: the places of objects whose first copy was bad.
    let mut alt: HashMap<usize, (PackName, Loc)> = HashMap::new();
    let each = store.t.read_gap;
    // The bytes between objects that this call may still read.
    let mut left = match gaps {
        Gaps::Batch => each,
        Gaps::Each => u64::MAX,
    };
    for _ in 0..LOOKS {
        // The places by pack.
        let mut places: BTreeMap<PackName, Vec<(Loc, usize)>> = BTreeMap::new();
        for i in &todo {
            let place = match alt.get(i) {
                Some(p) => Some(*p),
                None => from.place(&ids[*i])?,
            };
            let Some((pack, l)) = place else {
                return Err(from.lost(&ids[*i]));
            };
            places.entry(pack).or_default().push((l, *i));
        }
        // Room for each kind 1 object of the round (a repeated id counts
        // each time).
        let room = places.values().flatten().filter(|(l, _)| l.kind == 1).map(|(l, _)| l.raw as usize).sum();
        let mut dec = Decode::new(room);
        // The stored bytes of the distinct places, and the most gap bytes:
        // the room of the extent buffer of the round. A gap is only between
        // two distinct places of one pack, so a pack of n places has at most
        // n - 1 gaps, and a lone object gets a buffer of its exact size (a
        // kept 16 MiB chunk then holds 16 MiB, not 16 MiB + `read_gap`).
        let mut stored = 0u64;
        let mut joins = 0u64;
        for at in places.values_mut() {
            at.sort_by_key(|(l, _)| l.off);
            let mut last = None;
            for (l, _) in at.iter() {
                if last != Some(l.off) {
                    stored += u64::from(l.stored);
                    joins += u64::from(last.is_some());
                    last = Some(l.off);
                }
            }
        }
        let ext_room = stored.saturating_add(left.min(each.saturating_mul(joins)));
        let mut ext = Extent { buf: store.buffers.take(usize::try_from(ext_room).unwrap_or(usize::MAX)), parts: Vec::new() };
        let mut gone: Vec<(PackName, Vec<usize>)> = Vec::new();
        // The ids whose copy was bad, and that pack.
        let mut bad: Vec<(usize, PackName)> = Vec::new();
        let mut pending = start_reads(store, &places, limit, each, left);
        for (pack, at) in places {
            let mut join = Join { limit, each, left: &mut left };
            let mut failed = Vec::new();
            if !read_pack_into(store, pack, &at, ids, &mut join, &mut ext, &mut out, &mut dec, &mut failed, pending.remove(&pack))? {
                gone.push((pack, at.into_iter().map(|(_, i)| i).collect()));
            }
            bad.extend(failed.into_iter().map(|i| (i, pack)));
        }
        // The objects checked in place get their parts; the ids of a gone
        // pack get new parts in the next round.
        if !ext.parts.is_empty() {
            let b = out.push(ext.buf);
            for (i, range) in ext.parts {
                out.set(i, b, range);
            }
        }
        todo = Vec::new();
        if !bad.is_empty() {
            // #719: another copy of each bad one, or the error as before.
            let wanted: Vec<ObjectId> = bad.iter().map(|(i, _)| ids[*i]).collect();
            for ((i, pack), other) in bad.into_iter().zip(from.others(&wanted)?) {
                match other {
                    // A copy that the set could not note can come again.
                    Some(p) if p.0 != pack => {
                        alt.insert(i, p);
                        todo.push(i);
                    }
                    _ => {
                        let id = ids[i].to_hex();
                        return Err(corrupt(format_args!("object {id} in pack {pack}")));
                    }
                }
            }
        }
        if let Some((first, _)) = gone.first() {
            let first = *first;
            // The collector copied what is live, and deleted these.
            let names: Vec<PackName> = gone.iter().map(|(p, _)| *p).collect();
            if !from.relocate(&names)? {
                return Err(corrupt(format_args!("pack {first} is gone")));
            }
            for (_, at) in gone {
                for i in at {
                    alt.remove(&i);
                    todo.push(i);
                }
            }
        }
        if todo.is_empty() {
            return Ok(out.done().expect("each id has its bytes"));
        }
    }
    Err(corrupt("packs go away again and again"))
}

/// The decode buffer of a batch: taken from the pool at its first object,
/// with room for all objects that the caller counted.
pub(crate) struct Decode {
    at: Option<usize>,
    room: usize,
}

impl Decode {
    pub(crate) fn new(room: usize) -> Decode {
        Decode { at: None, room }
    }

    /// Checks the stored bytes of the object of the id at `i`, and writes
    /// its bytes after the filled bytes of the decode buffer: decompressed
    /// (kind 1) or copied (kind 0). Only checked bytes are committed. True:
    /// the id has its part.
    pub(crate) fn put(&mut self, store: &Store, out: &mut Fetching, i: usize, id: &ObjectId, l: &Loc, stored: &[u8]) -> bool {
        let room = self.room;
        let b = *self.at.get_or_insert_with(|| out.push(store.buffers.take(room)));
        let buf = out.buf(b);
        let start = buf.len();
        let raw = l.raw as usize;
        let good = if l.kind == 1 {
            // Exactly `raw` bytes: zstd changes the bytes of its output area.
            let ok = check_into(&store.codecs, store.hasher, id, l, stored, buf.area(raw)).is_some();
            if ok {
                buf.commit(raw);
            }
            ok
        } else {
            match check_into(&store.codecs, store.hasher, id, l, stored, &mut []) {
                Some(data) => {
                    buf.extend_from_slice(data);
                    true
                }
                None => false,
            }
        };
        if good {
            out.set(i, b, start..start + raw);
            out.counts.decoded_bytes += raw as u64;
        }
        good
    }
}

/// The join rule of the reads of a round.
struct Join<'a> {
    /// The most bytes of one read (an object larger than this is a read of
    /// its own).
    limit: u64,
    /// The most bytes of one gap.
    each: u64,
    /// The gap bytes that the batch may still read; a join takes them.
    left: &'a mut u64,
}

/// The extent buffer of a round: the reads go one after the other into it,
/// and the objects checked in place there, with their ranges.
struct Extent {
    buf: PooledBuf,
    parts: Vec<(usize, Range<usize>)>,
}

/// How often a read of a copy is tried before the copy counts as bad. The
/// check of the bytes against the id is exact: the same bytes on the disk give
/// the same result each time. One more read rules out a fault of one transfer
/// or of RAM. A third read finds nothing that the second does not. A bad copy
/// that is not bad costs little: this process stores the object again at its
/// next put, and reads another copy (#719).
pub(crate) const READS_OF_A_COPY: usize = 2;

// Planning and execution use exactly the same gap accounting.
fn run(at: &[(Loc, usize)], from: usize, join: &mut Join<'_>) -> (u64, usize, usize) {
    let first = u64::from(at[from].0.off);
    let mut end = at[from].0.end();
    let mut to = from + 1;
    while to < at.len() {
        let l = &at[to].0;
        let gap = u64::from(l.off).saturating_sub(end);
        // A repeated id (the same place) adds no byte to the read.
        if l.end() > end && (gap > join.each.min(*join.left) || l.end() - first > join.limit) {
            break;
        }
        *join.left -= gap;
        end = end.max(l.end());
        to += 1;
    }
    (first, (end - first) as usize, to)
}

/// A helper read of the first extent of a pack: its planned start and
/// length, and the ticket of its bytes.
struct PendingRead {
    first: u64,
    len: usize,
    task: crate::tasks::Ticket<storage::Result<Vec<u8>>>,
}

// Start only the first extent of each additional pack. The owner reads the
// first pack and verifies all results in the original order. A missing pack
// never starts a second range. The ordinary retry still bypasses the ticket.
fn start_reads(store: &Store, places: &BTreeMap<PackName, Vec<(Loc, usize)>>, limit: u64, each: u64, mut left: u64)
    -> BTreeMap<PackName, PendingRead>
{
    let mut pending = BTreeMap::new();
    if places.len() < 2 || store.t.parallel < 2 || !crate::tasks::enabled() {
        return pending;
    }
    for (i, (&pack, at)) in places.iter().take(store.t.parallel.min(32)).enumerate() {
        let mut join = Join { limit, each, left: &mut left };
        let mut from = 0;
        while from < at.len() {
            let (first, len, to) = run(at, from, &mut join);
            if i > 0 && from == 0 && len <= 2 << 20 {
                let s = store.clone();
                let Some(task) = crate::tasks::READ.submit(len, move || {
                    let mut bytes = vec![0; len];
                    let mut attempts = 0;
                    let result = s.again(|| {
                        attempts += 1;
                        s.packs.read(pack, first, &mut bytes)
                    });
                    crate::tasks::read_feedback(attempts > 1 || !matches!(&result, Ok(n) if *n == len));
                    let n = result?;
                    bytes.truncate(n);
                    Ok::<_, storage::StoreError>(bytes)
                }) else { return pending };
                pending.insert(pack, PendingRead { first, len, task });
            }
            from = to;
        }
    }
    pending
}

/// Reads objects of one pack into the extent buffer of the round. A read
/// joins the next object when the gap before it fits in the join rule and
/// the read stays at most `join.limit` bytes. False: the pack is gone. An
/// object whose bytes are wrong after [`READS_OF_A_COPY`] reads is a bad
/// copy: it goes to [`Store::bad`] and its place in `ids` to `bad`, and the
/// other objects of the pack are read.
#[allow(clippy::too_many_arguments, reason = "the parts of one round of a batch read")]
fn read_pack_into(
    store: &Store,
    pack: PackName,
    at: &[(Loc, usize)],
    ids: &[ObjectId],
    join: &mut Join<'_>,
    ext: &mut Extent,
    out: &mut Fetching,
    dec: &mut Decode,
    bad: &mut Vec<usize>,
    mut pending: Option<PendingRead>,
) -> Result<bool> {
    let mut from = 0;
    while from < at.len() {
        let (first, len, to) = run(at, from, join);
        // One wrong read is no damage.
        let mut left: Vec<&(Loc, usize)> = at[from..to].iter().collect();
        for _ in 0..READS_OF_A_COPY {
            // Each try reads after the filled bytes: a part of an earlier try
            // keeps its own checked bytes, which do not change.
            let base = ext.buf.len();
            let area = ext.buf.area(len);
            // The plan copies the gap budget. After a gone pack the budget
            // of this pack can differ from the plan: then the helper read is
            // not used, and the two reads of this copy stay direct reads.
            let read = match pending.take().filter(|p| p.first == first && p.len == len) {
                Some(PendingRead { task, .. }) => {
                    let (data, _charge) = task.take();
                    data.map(|bytes| {
                        area[..bytes.len()].copy_from_slice(&bytes);
                        bytes.len()
                    })
                }
                None => store.again(|| store.packs.read(pack, first, area)),
            };
            let n = match read {
                Err(e) if e.kind == ErrorKind::NotFound => return Ok(false),
                r => r?,
            };
            ext.buf.commit(n);
            out.counts.preads += 1;
            out.counts.extent_bytes += n as u64;
            let buf = &ext.buf;
            let parts = &mut ext.parts;
            left.retain(|(l, i)| {
                let start = base + (u64::from(l.off) - first) as usize;
                let range = start..start + l.stored as usize;
                // Only the bytes that this read gave.
                let Some(stored) = buf.get(range.clone()) else {
                    return true;
                };
                let good = match l.kind {
                    1 => dec.put(store, out, *i, &ids[*i], l, stored),
                    _ => check_into(&store.codecs, store.hasher, &ids[*i], l, stored, &mut []).is_some(),
                };
                if good && l.kind != 1 {
                    parts.push((*i, range));
                }
                !good
            });
            if left.is_empty() {
                break;
            }
        }
        for (_, i) in left {
            store.bad.add(ids[*i], pack.key);
            bad.push(*i);
        }
        from = to;
    }
    Ok(true)
}

/// Takes the id, the kind and the bytes of an object.
pub type OnObject<'a> = dyn FnMut(&ObjectId, u8, &[u8]) -> Result<()> + 'a;

/// Follows references from a root, and gives the kind and the bytes of each
/// object that has some. For tests and for a check of a commit.
pub fn walk(r: &Reader, refs: &dyn crate::Refs, f: &mut OnObject<'_>) -> Result<()> {
    let mut todo = vec![(r.commit.root, r.commit.kind)];
    let mut seen = HashSet::new();
    while let Some((id, kind)) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let data = r.get(&id)?;
        f(&id, kind, &data)?;
        refs.visit_refs(kind, &data, &mut |to, kind| {
            todo.push((to, kind));
            Ok(())
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance::{TestRefs, move_pack, node};
    use crate::pack::{Origin, read_table};
    use crate::record::moved_to_bytes;
    use crate::{Clock, ManualClock, Writer};
    use storage::PACK_KEY;
    use storage::mem_shared::MemShared;

    /// Sets the moved/ record of `pack`.
    fn set_moved(s: &Store, pack: PackName, to: &[PackName]) {
        let key = pack.key.to_string();
        let old = s.get(Space::Moved, &key).unwrap().map(|(_, v)| v);
        swap_sure(&*s.values, Space::Moved, &key, old.as_ref(), &moved_to_bytes(to)).unwrap();
    }

    /// #542: the moved/ records of two packs of a snapshot commit go through
    /// one gone pack, as when the collector moves both into one pack and later
    /// moves that pack again. The read of the first pack follows the records.
    /// The read of the second pack follows them again, and finds its object
    /// in a pack that the reader read already.
    #[test]
    fn a_second_pack_that_moved_through_a_followed_pack_is_found() {
        let m = Arc::new(MemShared::new());
        let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
        let clock: Arc<dyn Clock> = ManualClock::new();
        s.clock = clock;
        let w = Writer::open(&s).unwrap();
        let x = w.put(&[1; 3000]).unwrap();
        w.flush().unwrap();
        let y = w.put(&[2; 3000]).unwrap();
        w.flush().unwrap();
        let root = w.put_node(&node(&[x, y]), &[(x, 0), (y, 0)]).unwrap();
        let tag = w.publish_with_snapshot("t", root, 1, b"", &TestRefs).unwrap();
        w.close().unwrap();
        let tag_packs = crate::pack_list::commit_pack_vec(&s, &tag).unwrap();
        let pack_of = |id: &ObjectId| *tag_packs.iter().find(|p| read_table(&*m, **p).unwrap().entries.iter().any(|(i, _)| i == id)).unwrap();
        let (px, py) = (pack_of(&x), pack_of(&y));
        assert_ne!(px, py, "x and y are in two packs");

        let origin = |num| Origin { writer: WriterId(0x5eed), num };
        let (cx, cy) = (move_pack(&s, px, origin(1)).unwrap(), move_pack(&s, py, origin(2)).unwrap());
        // A pack that is not there.
        let q = PackName { key: PackKey([7; PACK_KEY]), len: 100 };
        set_moved(&s, px, &[q]);
        set_moved(&s, py, &[q]);
        set_moved(&s, q, &[cx, cy]);

        let r = Reader::open_tag(&s, "t", false).unwrap();
        assert_eq!(r.get(&x).unwrap(), [1; 3000]);
        assert_eq!(r.get(&y).unwrap(), [2; 3000]);
    }
}
