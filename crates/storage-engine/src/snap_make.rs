//! Makes the snapshot metadata object of a commit and stores it (OBJ-02,
//! D-09, D-10, D-16, D-18).
//!
//! 1. A walk of the tree from the root, in levels, as the collector marks
//!    (`collect.rs`): each level is a sorted file of (id, kind), and a node
//!    that an earlier level has is not read again. No set of seen ids is in
//!    RAM. Each node goes to the builder with its kind and its bytes, and each
//!    reached id (nodes and data) goes to an external sort.
//! 2. A join of the sorted reached ids with the sorted table records of the
//!    packs of the commit. A pack that is gone is followed through its moved/
//!    record, as a reader does. Each reached id gets one place (the first pack
//!    in the order of the list): the location table has every packed object
//!    that the commit reaches, nodes and data (D-10, owner answer B). An id
//!    that no pack has is `Missing`: the commit is not whole.
//!
//!    With a [`Keep`] (#540) a place counts only in a pack that the caller
//!    can hold. An id with no such place is read through `get` and copied
//!    to a new pack of the caller; after the join, a second join gives the
//!    places of the copies in the new packs. Thus the dictionary has only
//!    held packs and new packs. An id that `get` cannot read is its error.
//! 3. The builder of `snapshot.rs` writes the object to a spool file; the
//!    backend stores it once at `snap/<h2>/<hex>`. The packs of the commit are
//!    the dictionary of the object, in its order.
//!
//! RAM: the buffers of the external sorts (`Tuning::snapshot`), one sorted
//! level file per level of the tree when it fits its buffer, a batch of nodes,
//! the table of one pack per thread of `Tuning::parallel`, and the builder.
//! [`Built::peak_bytes`] is a model of these.

use crate::error::{Error, Result};
use crate::pack::{ID, Loc, u32_at};
use crate::snapshot::{Origin, SnapshotBuilder, SnapshotReader};
use crate::store::{Refs, Store};
use object_core::ObjectId;
use object_core::extsort::{READ_BUF, RecReader, SortCfg, SortedFile, Sorter, TmpDir};
use std::collections::BTreeSet;
use std::sync::Arc;
use storage::{ErrorKind, PackKey, PackName, SnapName};

/// An id and the kind of its node.
const NODE: usize = ID + 1;
/// An id, the number of its pack in the list (big-endian, so the first pack
/// sorts first), and its place: offset, stored, raw (little-endian), kind.
const PLACE: usize = ID + 4 + 13;
/// The most nodes that one read asks for.
const BATCH: usize = 32;
/// The tables that one call of `Store::tables` reads, between two beats.
const TABLES: usize = 64;

/// Reads objects in the order of the ids.
pub type GetMany<'a> = dyn Fn(&[ObjectId]) -> Result<Vec<Vec<u8>>> + 'a;

/// The packs that a build may name, and the copy of the objects that it
/// needs from other packs (#540, [`make_keeping`]).
pub struct Keep<'a> {
    /// True when the dictionary can name the pack: the caller holds it.
    pub held: &'a mut dyn FnMut(PackName) -> bool,
    /// Stores a copy of an object, with its raw bytes, in a new pack.
    pub copy: &'a mut dyn FnMut(ObjectId, &[u8]) -> Result<()>,
    /// Makes the copies durable, and gives the new packs that have them.
    pub done: &'a mut dyn FnMut() -> Result<Vec<PackName>>,
}

/// A stored snapshot object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    /// The key and the length of the object.
    pub name: SnapName,
    /// The dictionary of the object, in its order: the packs of the commit.
    pub packs: Vec<PackName>,
    /// The nodes and the locations in the object.
    pub nodes: u64,
    pub locations: u64,
    /// A model of the peak RAM of the build: the walk, the join and the
    /// builder, added (an upper bound).
    pub peak_bytes: usize,
}

/// The RAM model of the buffer of a sort after `pushes` records.
fn sort_ram(pushes: u64, cfg: SortCfg, n: usize) -> usize {
    pushes.min(cfg.chunk_records as u64) as usize * n
}

struct Walk<'a> {
    store: &'a Store,
    refs: &'a dyn Refs,
    get: &'a GetMany<'a>,
    beat: &'a mut dyn FnMut() -> Result<()>,
    b: SnapshotBuilder,
    ids: Sorter<ID>,
    ids_n: u64,
    nodes: u64,
    peak: usize,
}

impl Walk<'_> {
    fn sort<const N: usize>(&self) -> SortCfg {
        let c = self.store.t.snapshot;
        SortCfg { chunk_records: (c.sort_bytes / N).max(1), fan_in: c.fan_in }
    }

    fn sorter<const N: usize>(&self, name: &'static str) -> Result<Sorter<N>> {
        // The files of two sorts must not meet.
        let dir = TmpDir::new(&self.store.scratch)?;
        Ok(Sorter::new(Arc::new(dir), name, self.sort::<N>()))
    }

    /// Reads a batch of nodes, gives them to the builder, and adds what they
    /// refer to.
    fn follow(&mut self, todo: &mut Vec<[u8; NODE]>, found: &mut Sorter<NODE>, found_n: &mut u64, held: usize) -> Result<()> {
        if todo.is_empty() {
            return Ok(());
        }
        let ids: Vec<ObjectId> = todo.iter().map(|r| ObjectId(r[..ID].try_into().expect("an id"))).collect();
        let got = (self.get)(&ids)?;
        if got.len() != ids.len() {
            return Err(Error::Corrupt("a read of nodes gave fewer objects".into()));
        }
        let batch: usize = got.iter().map(Vec::len).sum();
        let sorts = sort_ram(self.ids_n, self.sort::<ID>(), ID) + sort_ram(*found_n, self.sort::<NODE>(), NODE);
        self.peak = self.peak.max(held + sorts + batch + self.b.peak_bytes());
        for ((id, rec), data) in ids.iter().zip(todo.iter()).zip(&got) {
            let kind = rec[ID];
            self.b.add_node(*id, kind, data)?;
            self.nodes += 1;
            let refs = self.refs;
            refs.visit_refs(kind, data, &mut |to, k| {
                self.ids.push(to.0)?;
                self.ids_n += 1;
                if k != 0 {
                    found.push(node(&to, k))?;
                    *found_n += 1;
                }
                Ok(())
            })?;
        }
        todo.clear();
        (self.beat)()
    }

    /// Step 1: the walk in levels. Gives the sorted reached ids.
    fn run(&mut self, root: ObjectId, kind: u8) -> Result<SortedFile<ID>> {
        self.ids.push(root.0)?;
        self.ids_n += 1;
        let mut found = self.sorter::<NODE>("snap-nodes")?;
        let mut found_n = 0u64;
        if kind != 0 {
            found.push(node(&root, kind))?;
            found_n += 1;
        }
        let mut levels: Vec<SortedFile<NODE>> = Vec::new();
        let mut level_ram = 0usize;
        loop {
            let next = found.finish()?;
            let next_n = found_n;
            found = self.sorter("snap-nodes")?;
            found_n = 0;
            let mut fresh = self.sorter::<NODE>("snap-level")?;
            let mut fresh_n = 0u64;
            let mut olds = Vec::new();
            for f in &levels {
                let mut r = f.reader()?;
                let first = r.next_rec()?;
                olds.push((r, first));
            }
            // The level files, the readers of the earlier levels and of this
            // one, and the buffer of this level.
            let held = level_ram + (levels.len() + 1) * READ_BUF + sort_ram(next_n, self.sort::<NODE>(), NODE);
            let mut todo = Vec::new();
            let mut r = next.reader()?;
            while let Some(rec) = r.next_rec()? {
                if has(&mut olds, &rec)? {
                    continue;
                }
                fresh.push(rec)?;
                fresh_n += 1;
                todo.push(rec);
                if todo.len() == BATCH {
                    let fresh_ram = sort_ram(fresh_n, self.sort::<NODE>(), NODE);
                    self.follow(&mut todo, &mut found, &mut found_n, held + fresh_ram)?;
                }
            }
            let fresh_ram = sort_ram(fresh_n, self.sort::<NODE>(), NODE);
            self.follow(&mut todo, &mut found, &mut found_n, held + fresh_ram)?;
            if fresh_n == 0 {
                break;
            }
            // A level that fits its buffer stays in RAM.
            level_ram += fresh_ram;
            levels.push(fresh.finish()?);
        }
        let empty = self.sorter("snap-ids")?;
        let ids = std::mem::replace(&mut self.ids, empty);
        Ok(ids.finish()?)
    }
}

type Cursor<const N: usize> = (RecReader<N>, Option<[u8; N]>);

/// The record is in one of the files. The records of the calls go up.
fn has<const N: usize>(files: &mut [Cursor<N>], rec: &[u8; N]) -> Result<bool> {
    let mut found = false;
    for (r, now) in files {
        while now.is_some_and(|n| n < *rec) {
            *now = r.next_rec()?;
        }
        found |= *now == Some(*rec);
    }
    Ok(found)
}

fn node(id: &ObjectId, kind: u8) -> [u8; NODE] {
    let mut rec = [0; NODE];
    rec[..ID].copy_from_slice(&id.0);
    rec[ID] = kind;
    rec
}

fn place(id: &ObjectId, pack: usize, l: &Loc) -> [u8; PLACE] {
    let mut rec = [0; PLACE];
    rec[..ID].copy_from_slice(&id.0);
    rec[ID..ID + 4].copy_from_slice(&(pack as u32).to_be_bytes());
    rec[ID + 4..ID + 8].copy_from_slice(&l.off.to_le_bytes());
    rec[ID + 8..ID + 12].copy_from_slice(&l.stored.to_le_bytes());
    rec[ID + 12..ID + 16].copy_from_slice(&l.raw.to_le_bytes());
    rec[ID + 16] = l.kind;
    rec
}

/// Step 2: the table records of the packs, sorted by id. A pack that is gone
/// is followed through its moved/ record. Gives the packs in the order of
/// their numbers in the records, and the RAM model of the sort.
fn places(
    store: &Store,
    packs: &[PackName],
    beat: &mut dyn FnMut() -> Result<()>,
) -> Result<(Vec<PackName>, SortedFile<PLACE>, usize)> {
    let c = store.t.snapshot;
    let cfg = SortCfg { chunk_records: (c.sort_bytes / PLACE).max(1), fan_in: c.fan_in };
    let mut sorter: Sorter<PLACE> = Sorter::new(Arc::new(TmpDir::new(&store.scratch)?), "snap-places", cfg);
    let mut pushed = 0u64;
    let mut loaded: Vec<PackName> = Vec::new();
    let mut seen: BTreeSet<PackName> = BTreeSet::new();
    let mut table_ram = 0usize;
    let mut names: Vec<PackName> = packs.iter().copied().filter(|p| seen.insert(*p)).collect();
    while !names.is_empty() {
        let mut gone = Vec::new();
        for part in names.chunks(TABLES) {
            store.tables(part, &mut |name, table| {
                match table {
                    Some(t) => {
                        let n = loaded.len();
                        loaded.push(name);
                        table_ram = table_ram.max(t.entries.len() * (ID + std::mem::size_of::<Loc>()));
                        for (id, l) in &t.entries {
                            sorter.push(place(id, n, l))?;
                            pushed += 1;
                        }
                    }
                    None => gone.push(name),
                }
                Ok(())
            })?;
            beat()?;
        }
        names = Vec::new();
        for p in gone {
            for to in store.moved(p)?.unwrap_or_default() {
                if seen.insert(to) {
                    names.push(to);
                }
            }
        }
    }
    // Each thread of `Store::tables` reads one table, and its channel holds
    // as many more.
    let ram = sort_ram(pushed, cfg, PLACE) + 2 * table_ram * store.t.parallel.max(1) + (cfg.fan_in + 2) * READ_BUF;
    Ok((loaded, sorter.finish()?, ram))
}

/// Builds the snapshot object of the commit of `root` and `kind`, whose
/// objects are in `packs`, and stores it. `get` reads nodes; `beat` is called
/// between steps, so the caller can renew its leases. The object has the
/// origin `origin` (D-16): the caller holds its number in its in-flight set.
#[allow(clippy::too_many_arguments, reason = "the parts of a commit, its reader and the caller's beat")]
pub fn make(
    store: &Store,
    origin: Origin,
    root: ObjectId,
    kind: u8,
    refs: &dyn Refs,
    packs: &[PackName],
    get: &GetMany<'_>,
    beat: &mut dyn FnMut() -> Result<()>,
) -> Result<Built> {
    make_keeping(store, origin, root, kind, refs, packs, get, beat, None)
}

/// [`make`]. With `keep`, the dictionary names only the packs that
/// `keep.held` accepts, and the new packs of `keep.copy` (#540): an object
/// that the commit reaches and that no held pack has is read through `get`,
/// one at a time, and copied.
#[allow(clippy::too_many_arguments, reason = "the parts of a commit, its reader, the caller's beat and its packs")]
pub fn make_keeping(
    store: &Store,
    origin: Origin,
    root: ObjectId,
    kind: u8,
    refs: &dyn Refs,
    packs: &[PackName],
    get: &GetMany<'_>,
    beat: &mut dyn FnMut() -> Result<()>,
    mut keep: Option<&mut Keep<'_>>,
) -> Result<Built> {
    let b = SnapshotBuilder::new(&store.scratch, store.hasher, store.t.snapshot, origin)?;
    let c = store.t.snapshot;
    let id_cfg = SortCfg { chunk_records: (c.sort_bytes / ID).max(1), fan_in: c.fan_in };
    let ids = Sorter::new(Arc::new(TmpDir::new(&store.scratch)?), "snap-ids", id_cfg);
    let mut walk = Walk { store, refs, get, beat, b, ids, ids_n: 0, nodes: 0, peak: 0 };
    let reached = walk.run(root, kind)?;
    let Walk { mut b, beat, nodes, peak: walk_peak, ids_n, .. } = walk;

    // Step 2: the join.
    let (loaded, places, places_ram) = places(store, packs, beat)?;
    let mut locations = 0u64;
    let mut r = places.reader()?;
    let mut now = r.next_rec()?;
    let mut ids = reached.reader()?;
    // With a `Keep`: whether the caller holds each loaded pack, and the ids
    // that were copied (they come in id order).
    let mut held: Vec<Option<bool>> = vec![None; loaded.len()];
    let mut copied: Option<Sorter<ID>> = None;
    let (mut copied_n, mut largest) = (0u64, 0usize);
    while let Some(id) = ids.next_rec()? {
        while now.is_some_and(|rec| rec[..ID] < id[..]) {
            now = r.next_rec()?;
        }
        let oid = ObjectId(id);
        // The first place in a pack that counts. The order of the packs in
        // `loaded` is the order in which their tables came. #719: a copy that
        // is known to be bad is the place only when no other copy counts.
        let mut found = None;
        let mut bad_one = None;
        while let Some(rec) = now.filter(|rec| rec[..ID] == id[..]) {
            let n = u32::from_be_bytes(rec[ID..ID + 4].try_into().expect("4 bytes")) as usize;
            let counts = match keep.as_deref_mut() {
                None => true,
                Some(k) => *held[n].get_or_insert_with(|| (k.held)(loaded[n])),
            };
            if counts && store.bad.has(&oid, &loaded[n].key) {
                bad_one.get_or_insert((n, rec));
            } else if counts {
                found = Some((n, rec));
                break;
            }
            now = r.next_rec()?;
        }
        let found = found.or(bad_one);
        let Some((n, rec)) = found else {
            let Some(k) = keep.as_deref_mut() else {
                return Err(Error::Missing(oid));
            };
            // No held pack has it: a copy goes to a new pack (#540).
            let data = get(&[oid])?.pop().ok_or(Error::Missing(oid))?;
            largest = largest.max(data.len());
            (k.copy)(oid, &data)?;
            let to = match &mut copied {
                Some(to) => to,
                None => copied.insert(Sorter::new(Arc::new(TmpDir::new(&store.scratch)?), "snap-copied", id_cfg)),
            };
            to.push(id)?;
            copied_n += 1;
            beat()?;
            continue;
        };
        let pack = loaded[n];
        b.add_location(oid, ObjectId(pack.key.0), pack.len, loc_of(&rec))?;
        locations += 1;
        locations_beat(locations, beat)?;
    }
    let mut join_peak = places_ram + 2 * READ_BUF + sort_ram(ids_n, id_cfg, ID) + largest;
    drop((r, ids, places, reached));

    // The places of the copies, in the new packs.
    if let (Some(k), Some(copied)) = (keep, copied) {
        let new = (k.done)()?;
        let (loaded, places, ram) = self::places(store, &new, beat)?;
        let mut r = places.reader()?;
        let mut now = r.next_rec()?;
        let copied = copied.finish()?;
        let mut ids = copied.reader()?;
        while let Some(id) = ids.next_rec()? {
            while now.is_some_and(|rec| rec[..ID] < id[..]) {
                now = r.next_rec()?;
            }
            let oid = ObjectId(id);
            let rec = match now {
                Some(rec) if rec[..ID] == id[..] => rec,
                _ => return Err(Error::Corrupt(format!("the copy of {} is in no new pack", oid.to_hex()))),
            };
            let n = u32::from_be_bytes(rec[ID..ID + 4].try_into().expect("4 bytes")) as usize;
            let pack = loaded[n];
            b.add_location(oid, ObjectId(pack.key.0), pack.len, loc_of(&rec))?;
            locations += 1;
            locations_beat(locations, beat)?;
        }
        join_peak = join_peak.max(ram + 2 * READ_BUF + sort_ram(copied_n, id_cfg, ID));
    }

    // Step 3: the object, stored once.
    let spool = b.finish()?;
    let name = SnapName { key: PackKey(spool.key.0), len: spool.len };
    let packs = {
        let read = |off: u64, buf: &mut [u8]| spool.read_at(off, buf);
        let object = SnapshotReader::open(read, spool.len, store.hasher)?;
        let mut out = Vec::new();
        object.packs(|_, key, len| out.push(PackName { key: PackKey(key.0), len }))?;
        out
    };
    let file = std::fs::File::open(spool.path())?;
    match store.packs.snap_write(name, &file) {
        Ok(()) => {}
        // The key has the origin in it, and an origin is used one time: a key
        // that is there is not this build.
        Err(e) if e.kind == ErrorKind::AlreadyExists => {
            return Err(Error::Corrupt(format!("the snapshot object {name} is there before its write")));
        }
        Err(e) => return Err(e.into()),
    }
    Ok(Built { name, packs, nodes, locations, peak_bytes: walk_peak + join_peak + spool.peak_bytes })
}

/// The place of a record of the join. `Loc::pack` is not used.
fn loc_of(rec: &[u8; PLACE]) -> Loc {
    Loc {
        pack: 0,
        off: u32_at(rec, ID + 4),
        stored: u32_at(rec, ID + 8),
        raw: u32_at(rec, ID + 12),
        kind: rec[ID + 16],
    }
}

/// Calls `beat` every 64 Ki locations.
fn locations_beat(n: u64, beat: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    match n % (64 << 10) {
        0 => beat(),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance::{TestRefs, blob, node as node_of};
    use crate::manual_clock::ManualClock;
    use crate::record::Commit;
    use crate::snapshot::SnapshotCfg;
    use crate::store::Clock;
    use crate::{Reader, Writer};
    use storage::WriterId;
    use storage::mem_shared::MemShared;

    /// T-48-17: an object whose node page holds other bytes than its id (a
    /// well-made object, under the key of its own bytes) gives Corrupt for
    /// that node, never the other bytes; a data object of it still reads.
    #[test]
    fn a_bad_node_in_the_object_is_damaged() {
        let m = Arc::new(MemShared::new());
        let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
        let clock: Arc<dyn Clock> = ManualClock::new();
        s.clock = clock;
        let w = Writer::open(&s).unwrap();
        let data = w.put(&blob(1)).unwrap();
        let bytes = node_of(&[data]);
        let root = w.put_node(&bytes, &[(data, 0)]).unwrap();
        let good = w.publish_with_snapshot("good", root, 1, b"", &TestRefs).unwrap();
        w.close().unwrap();

        // The same object, with one byte of the node changed.
        let name = good.snap.unwrap();
        let read = |off: u64, buf: &mut [u8]| -> Result<()> {
            s.packs.snap_read(name, off, buf)?;
            Ok(())
        };
        let object = SnapshotReader::open(read, name.len, s.hasher).unwrap();
        let mut b = SnapshotBuilder::new(&s.scratch, s.hasher, SnapshotCfg::default(), Origin { writer: WriterId(9), num: 9 }).unwrap();
        let mut bad = bytes.clone();
        bad[5] ^= 0xff;
        b.add_node(root, 1, &bad).unwrap();
        for id in [root, data] {
            let (key, len, loc) = object.location(&id).unwrap().unwrap();
            b.add_location(id, key, len, loc).unwrap();
        }
        let spool = b.finish().unwrap();
        let bad_name = SnapName { key: PackKey(spool.key.0), len: spool.len };
        s.packs.snap_write(bad_name, &std::fs::File::open(spool.path()).unwrap()).unwrap();
        let commit = Commit { mark: 7, snap: Some(bad_name), ..good.clone() };
        s.create_tag(&crate::store::key_of("bad").unwrap(), &commit).unwrap();

        let r = Reader::open_tag(&s, "bad", false).unwrap();
        assert!(matches!(r.get(&root), Err(Error::Corrupt(_))), "a bad node is damaged");
        assert_eq!(r.get(&data).unwrap(), blob(1), "a data object of the object reads");
        let r = Reader::open_tag(&s, "good", false).unwrap();
        assert_eq!(r.get(&root).unwrap(), bytes);
    }
}
