//! A reader of one commit. It stays at this commit, also when the branch
//! moves. It never lists the store: the commit names its packs, and a pack that
//! the collector deleted has a record that says where its objects are.

use crate::error::{Error, Result, corrupt};
use crate::index::Index;
use crate::pack::{Loc, check};
use crate::record::{Commit, Lease};
use crate::store::Store;
use object_core::ObjectId;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use storage::{ErrorKind, Listed, PackName, Space, TempScratch, Version, WriterId, swap_sure};

struct Known {
    index: Index,
    packs: Vec<PackName>,
    /// The packs that were looked at.
    seen: HashSet<PackName>,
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
    known: Mutex<Known>,
    hold: Option<Mutex<Hold>>,
    /// Reads every pack, not one commit: an object that is not there is Missing.
    every: bool,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How often a read looks for a pack that moved.
const LOOKS: usize = 8;

impl Reader {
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
            packs,
        };
        let mut r = Self::at(store, commit, None)?;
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
        let scratch = Arc::new(TempScratch::new(&store.scratch));
        let r = Reader {
            store: store.clone(),
            known: Mutex::new(Known {
                index: Index::new(scratch, store.t.index_in_ram, crate::index::DEFAULT_CACHE),
                packs: Vec::new(),
                seen: HashSet::new(),
            }),
            commit,
            hold,
            every: false,
        };
        r.load(&mut lock(&r.known), r.commit.packs.clone())?;
        Ok(r)
    }

    /// The commit.
    pub fn commit(&self) -> &Commit {
        &self.commit
    }

    /// Reads the tables of packs, and of those that they moved to.
    fn load(&self, known: &mut Known, mut names: Vec<PackName>) -> Result<bool> {
        let mut any = false;
        while !names.is_empty() {
            names.retain(|n| known.seen.insert(*n));
            let mut gone = Vec::new();
            self.store.tables(&names, &mut |name, table| {
                match table {
                    Some(entries) => {
                        any = true;
                        let pack = known.packs.len() as u64;
                        known.packs.push(name);
                        for (id, l) in entries {
                            known.index.add(id, Loc { pack, ..l })?;
                        }
                    }
                    None => gone.push(name),
                }
                Ok(())
            })?;
            names = self.moved(&gone)?;
        }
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
    /// An object that is not there is Corrupt: the commit needs it.
    pub fn get_many(&self, ids: &[ObjectId]) -> Result<Vec<Vec<u8>>> {
        match read_located(&self.store, self, ids) {
            // With no lease the collector could delete the commit: that is no
            // damage.
            Err(Error::Corrupt(_)) if !self.hold_alive()? => Err(Error::LeaseLost),
            r => r,
        }
    }

    /// The bytes of the object before compression, as the table of its pack
    /// says, or `None` when no pack of the commit has it. No read of the data,
    /// so a caller can bound the bytes of a batch before it reads, and can tell
    /// an object that no pack has from one whose bytes are bad.
    pub fn len_of(&self, id: &ObjectId) -> Result<Option<u32>> {
        Ok(lock(&self.known).index.find(id)?.map(|l| l.raw))
    }

    /// The reader has a hold, and its lease is still there. False with no hold.
    pub(crate) fn holds(&self) -> Result<bool> {
        Ok(self.hold.is_some() && self.hold_alive()?)
    }

    /// The object is in one of the packs of the commit. No read of the data.
    pub(crate) fn has(&self, id: &ObjectId) -> Result<bool> {
        Ok(lock(&self.known).index.find(id)?.is_some())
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
        let known = lock(&self.known);
        let found = known.index.find(id)?;
        Ok(found.map(|l| (known.packs[l.pack as usize], l)))
    }

    fn relocate(&self, gone: &[PackName]) -> Result<bool> {
        let moved = self.moved(gone)?;
        let mut known = lock(&self.known);
        // The newer place of an object counts, so a pack that is known
        // already is read again.
        for m in &moved {
            known.seen.remove(m);
        }
        self.load(&mut known, moved)
    }

    fn lost(&self, id: &ObjectId) -> Error {
        Reader::lost(self, id)
    }
}

/// Where the objects of a reader or of a writer are. A call of it does no read
/// of the backend that a writer would hold a lock for.
pub(crate) trait Places {
    /// The pack and the place of an object, or `None`.
    fn place(&self, id: &ObjectId) -> Result<Option<(PackName, Loc)>>;
    /// The packs are gone: looks for their new places. False: nothing new.
    fn relocate(&self, gone: &[PackName]) -> Result<bool>;
    /// The error for an object that is in no pack.
    fn lost(&self, id: &ObjectId) -> Error;
}

/// Reads objects, in the order of the ids. The caller bounds the bytes. Near
/// objects are one read, a pack that moved is followed, and each object is
/// checked against its id. No lock is held here: `from` takes its own lock for
/// the time of a look-up only.
pub(crate) fn read_located(
    store: &Store,
    from: &dyn Places,
    ids: &[ObjectId],
) -> Result<Vec<Vec<u8>>> {
    let mut out: Vec<Option<Vec<u8>>> = vec![None; ids.len()];
    let mut todo: Vec<usize> = (0..ids.len()).collect();
    for _ in 0..LOOKS {
        // The places by pack.
        let mut places: BTreeMap<PackName, Vec<(Loc, usize)>> = BTreeMap::new();
        for i in &todo {
            let Some((pack, l)) = from.place(&ids[*i])? else {
                return Err(from.lost(&ids[*i]));
            };
            places.entry(pack).or_default().push((l, *i));
        }
        let mut gone: Vec<(PackName, Vec<usize>)> = Vec::new();
        for (pack, mut at) in places {
            at.sort_by_key(|(l, _)| l.off);
            if !read_pack(store, pack, &at, ids, &mut out)? {
                gone.push((pack, at.into_iter().map(|(_, i)| i).collect()));
            }
        }
        let Some((first, _)) = gone.first() else {
            return Ok(out.into_iter().flatten().collect());
        };
        let first = *first;
        // The collector copied what is live, and deleted these.
        let names: Vec<PackName> = gone.iter().map(|(p, _)| *p).collect();
        if !from.relocate(&names)? {
            return Err(corrupt(format_args!("pack {first} is gone")));
        }
        todo = gone.into_iter().flat_map(|(_, i)| i).collect();
    }
    Err(corrupt("packs go away again and again"))
}

/// Reads objects of one pack. False: the pack is gone.
fn read_pack(
    store: &Store,
    pack: PackName,
    at: &[(Loc, usize)],
    ids: &[ObjectId],
    out: &mut [Option<Vec<u8>>],
) -> Result<bool> {
    let t = &store.t;
    let mut from = 0;
    while from < at.len() {
        let first = u64::from(at[from].0.off);
        let mut end = at[from].0.end();
        let mut to = from + 1;
        // Near objects are one read.
        while to < at.len()
            && u64::from(at[to].0.off) <= end + t.read_gap
            && at[to].0.end().max(end) - first <= t.read_bytes
        {
            end = end.max(at[to].0.end());
            to += 1;
        }
        // One wrong read is no damage.
        let mut left: Vec<&(Loc, usize)> = at[from..to].iter().collect();
        for _ in 0..3 {
            let mut buf = vec![0; (end - first) as usize];
            let read = || store.packs.read(pack, first, &mut buf);
            let n = match store.again(read) {
                Err(e) if e.kind == ErrorKind::NotFound => return Ok(false),
                r => r?,
            };
            left.retain(|(l, i)| {
                let start = (u64::from(l.off) - first) as usize;
                let stored = buf[..n].get(start..start + l.stored as usize);
                let data = stored.and_then(|s| check(store.hasher, &ids[*i], l, s));
                let bad = data.is_none();
                out[*i] = data;
                bad
            });
            if left.is_empty() {
                break;
            }
        }
        if let Some((_, i)) = left.first() {
            let id = ids[*i].to_hex();
            return Err(corrupt(format_args!("object {id} in pack {pack}")));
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
        todo.extend(refs.refs(kind, &data)?);
    }
    Ok(())
}
