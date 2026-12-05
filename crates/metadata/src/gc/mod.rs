//! The scrub walk and the roots of a verify pass.
//!
//! The mark and sweep of the old collector (the exact mark, the partitioned
//! mark and the online GC) is gone: object collection is off until the store
//! engine collector is on (phase 41). What stays is:
//! - [`scrub_objects`]: the verify pass of `slicefs scrub`
//! - [`GcRoots`]: the roots that the pass starts from
//! - `verify_closure`: the closure check of a raw-hash ref

use std::sync::Arc;

use chunk_store::{ChunkStore, ObjectId, ID_LEN};
use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use slicefs_traits::metadata::MetaError;

use crate::store::{for_each_referenced, for_each_referenced_lenient, Ref};
use crate::store_io::{to_id, NodeReader};

/// The roots of a GC or a scrub (GC-01): one list of metadata roots (the tree
/// of each commit that a ref or the mounted head names) and one of file roots
/// (the commit objects themselves; each is one engine object, not a file
/// value). The only source is
/// `Registry::gc_roots`; a commit's parents are not in either list (CMT-03).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcRoots {
    pub meta_roots: Vec<ObjectKey>,
    pub file_roots: Vec<ObjectKey>,
}

impl GcRoots {
    /// Add a commit and its tree; a key that is already in its list stays once.
    pub fn push_commit(&mut self, commit: ObjectKey, tree: ObjectKey) {
        if !self.file_roots.contains(&commit) {
            self.file_roots.push(commit);
        }
        if !self.meta_roots.contains(&tree) {
            self.meta_roots.push(tree);
        }
    }
}

/// An error of the temp files of the mark: an I/O error stays one (a full
/// disk, a removed or read-only `gc-tmp` is not damaged metadata).
fn tmp_err(e: chunk_store::Error) -> MetaError {
    match e {
        chunk_store::Error::Io(e) => MetaError::Io(e),
        e => MetaError::Corrupted(format!("GC mark: temp file: {e}")),
    }
}

/// The closure check of a raw-hash ref (protocol C step 3, phase 32): every
/// object that a GC mark of `commit` would keep exists. That is the commit
/// object, each node of the five map trees, each page of each manifest list,
/// spilled value and content object, and each chunk those list (checked with
/// `ChunkStore::try_contains`: a read of the leaf chunks is not needed and would
/// not show a missing one). An error names the missing object and its value.
/// A read I/O error stays `MetaError::Io` (the walk keeps it too), also an
/// index read error of the chunk check (`ChunkStore::try_contains`).
///
/// It streams as the mark does: one path of nodes at a time, no list of keys,
/// no sorter, so RAM does not grow with the state. It does not touch: no GC
/// may run while its answer is trusted (`put_ref` rechecks `gc_state` under
/// `commit_lock` before it publishes).
pub(crate) fn verify_closure(cs: &Arc<ChunkStore>, commit: &ObjectKey, tree: &ObjectKey) -> Result<(), MetaError> {
    check_object(cs, commit)?;
    check_tree(cs, tree)
}

/// The one object `key` (a commit) is in the store.
fn check_object(cs: &ChunkStore, key: &ObjectKey) -> Result<(), MetaError> {
    match cs.try_contains(&to_id(key)) {
        Ok(true) => Ok(()),
        Ok(false) => Err(MetaError::Corrupted(format!("object {} is missing", key.to_hex()))),
        Err(chunk_store::Error::Io(e)) => Err(MetaError::Io(e)),
        Err(e) => Err(MetaError::Corrupted(format!("object {}: {e}", key.to_hex()))),
    }
}

/// The walk of [`verify_closure`] on the root record `tree`. The root record,
/// the map nodes and the manifest pages are read by the walk.
fn check_tree(cs: &Arc<ChunkStore>, tree: &ObjectKey) -> Result<(), MetaError> {
    // A manifest or content key often repeats on the next entry.
    let mut last: Option<ObjectKey> = None;
    for_each_referenced(&mut NodeReader(Arc::clone(cs)), tree, &mut |r, k| match r {
        // The walk loaded this node, so it exists.
        Ref::Tree | Ref::Object => Ok(()),
        Ref::Node | Ref::Content => {
            if last == Some(k) {
                return Ok(());
            }
            check_value(cs, &k)?;
            last = Some(k);
            Ok(())
        }
    })
}

/// The objects of the file value `key` (its nodes and chunks) are all in the
/// store.
fn check_value(cs: &ChunkStore, key: &ObjectKey) -> Result<(), MetaError> {
    let mut missing = None;
    let mut failed = None;
    chunk_store::file::for_each_file_object(cs, to_id(key), |id| {
        if missing.is_some() || failed.is_some() {
            return;
        }
        match cs.try_contains(&id) {
            Ok(true) => {}
            Ok(false) => missing = Some(id),
            Err(e) => failed = Some(e),
        }
    })
    .and_then(|()| failed.map_or(Ok(()), Err))
    .map_err(|e| match e {
        // A read I/O error (or a store wait timeout), also one of the index,
        // is not a lost object.
        chunk_store::Error::Io(e) => MetaError::Io(e),
        e => MetaError::Corrupted(format!("object {}: {e}", key.to_hex())),
    })?;
    match missing {
        Some(id) => Err(MetaError::Corrupted(format!("object {id:?} of value {} is missing", key.to_hex()))),
        None => Ok(()),
    }
}

/// A find of [`scrub_objects`]. Damage is a find, never an `Err`.
#[derive(Debug)]
pub enum ScrubFind {
    /// An object of the walk that a read refused (missing, damaged, an
    /// unknown hash tag, or an I/O error).
    Bad { id: ObjectId, error: chunk_store::Error },
    /// A walk that stopped: `key` is the root, or the file value, whose
    /// walk stopped (the node that failed is read again by the object
    /// pass, so a bad chunk-store object of it is a `Bad` find too).
    Walk { key: ObjectKey, error: MetaError },
}

/// The counts of [`scrub_objects`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ScrubCounts {
    /// The unique file values opened (spilled xattr values, file contents).
    pub values: u64,
    /// The unique objects read with no error.
    pub objects: u64,
}

/// The verify pass of `slicefs scrub`: read each object that `roots` (the
/// trees and the commit objects of the registry roots) reach once, and give
/// each object that a read refuses, and each walk that stops, to `found`.
///
/// 1. The walk of each root (`for_each_referenced_lenient`, as the GC mark): the
///    file values go to a key sorter. The nodes of the map trees are read and
///    checked by the walk itself and go nowhere, but the root record and the pages go to the
///    object sorter of step 3, and so do the commit objects.
/// 2. The values, read back sorted and unique: the walk of each one
///    (`for_each_file_object`) gives every object ID (manifest nodes and
///    chunks) to an object sorter.
/// 3. The IDs, read back sorted and unique: `ChunkStore::read` of each
///    checks the record CRC and the hash that the tag of the ID names.
///
/// RAM does not grow with the object, file or root count: two external
/// sorters in `<store>/gc-tmp` (`ChunkStore::gc_sorter`; each keeps at
/// most `ChunkStore::gc_sort_chunk_records` records in RAM, then spills to
/// a temp file, removed when the sorter ends, also on an error) and one
/// node path of a walk. No list of all keys and no set of all objects.
///
/// `Err` only when scrub cannot run: an error of a sorter or of its temp
/// files. Bad data is a `Walk` find. The walk of a root goes on after a
/// bad manifest or a bad map tree (`for_each_referenced_lenient`), so one
/// bad node does not hide the rest of the root; a root record that cannot
/// be read ends the walk of that root. The walk of a value ends at its
/// first error.
pub fn scrub_objects(
    cs: &Arc<ChunkStore>,
    roots: &GcRoots,
    found: &mut dyn FnMut(ScrubFind),
) -> Result<ScrubCounts, MetaError> {
    let mut counts = ScrubCounts::default();
    let mut keys = cs.gc_sorter::<KEY_BYTES>("scrub-keys").map_err(tmp_err)?;
    let mut objects = cs.gc_sorter::<ID_LEN>("scrub-objects").map_err(tmp_err)?;
    // The commit objects are single objects: each goes to the object pass.
    for k in &roots.file_roots {
        objects.push(k.0).map_err(MetaError::Io)?;
    }
    let mut io = NodeReader(Arc::clone(cs));
    for root in &roots.meta_roots {
        // A sorter error ends the walk: `bad` returns it while it is set.
        let sort_err = std::cell::RefCell::new(None);
        let walked = for_each_referenced_lenient(
            &mut io,
            root,
            &mut |r, k| match r {
                Ref::Tree => Ok(()),
                // Read by the walk, and again by the object pass.
                Ref::Object => objects.push(k.0).map_err(|e| {
                    let msg = e.to_string();
                    *sort_err.borrow_mut() = Some(e);
                    MetaError::Io(std::io::Error::other(msg))
                }),
                Ref::Node | Ref::Content => keys.push(k.0).map_err(|e| {
                    let msg = e.to_string();
                    *sort_err.borrow_mut() = Some(e);
                    MetaError::Io(std::io::Error::other(msg))
                }),
            },
            &mut |error| {
                if sort_err.borrow().is_some() {
                    return Err(error);
                }
                found(ScrubFind::Walk { key: *root, error });
                Ok(())
            },
        );
        if let Some(e) = sort_err.into_inner() {
            return Err(MetaError::Io(e));
        }
        if let Err(error) = walked {
            found(ScrubFind::Walk { key: *root, error });
        }
    }
    let sorted = keys.finish().map_err(MetaError::Io)?;
    let mut values = sorted.reader().map_err(MetaError::Io)?;
    while let Some(rec) = values.next_rec().map_err(MetaError::Io)? {
        let v = ObjectKey(rec);
        counts.values += 1;
        let mut sort_err = None;
        let walked = chunk_store::file::for_each_file_object(cs, to_id(&v), |id| {
            if sort_err.is_none()
                && let Err(e) = objects.push(id.0)
            {
                sort_err = Some(e);
            }
        });
        if let Some(e) = sort_err {
            return Err(MetaError::Io(e));
        }
        if let Err(e) = walked {
            found(ScrubFind::Walk { key: v, error: MetaError::Corrupted(format!("file value {}: {e}", &v.to_hex()[..16])) });
        }
    }
    drop(values);
    drop(sorted);
    let sorted = objects.finish().map_err(MetaError::Io)?;
    let mut ids = sorted.reader().map_err(MetaError::Io)?;
    while let Some(rec) = ids.next_rec().map_err(MetaError::Io)? {
        let id = ObjectId(rec);
        match cs.read(&id) {
            Ok(_) => counts.objects += 1,
            Err(error) => found(ScrubFind::Bad { id, error }),
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use chunk_store::file::file_objects;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};

    use super::*;
    use crate::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore};
    use crate::store_io::{put_value, StoreIo};

    /// A chunk store on a directory. (The sorters of the front have fixed
    /// sizes: a test no longer makes them spill with a small option.)
    fn open(dir: &std::path::Path) -> Arc<ChunkStore> {
        Arc::new(ChunkStore::open(dir, crate::refs::options()).unwrap())
    }

    fn add_file(m: &DictMetadataStore, cs: &ChunkStore, parent: u64, name: &str, bytes: &[u8]) {
        let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        m.link(parent, name, ino).unwrap();
        let key = put_value(cs, bytes).unwrap();
        m.set_manifest(ino, &[key]).unwrap();
        m.increment_refcount(&key);
    }

    /// Four roots (one twice) of one tree: shared values, a removed file, a
    /// changed file, an xattr. And a value that only a file root holds.
    fn build(cs: &Arc<ChunkStore>) -> (Vec<ObjectKey>, ObjectKey) {
        let m = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(cs)))));
        let r = m.root_ino();
        let sub = m.create_directory(r, "sub", &InodeMeta::new_directory(0, 0, 0, 0o40755)).unwrap();
        for i in 0..20 {
            let parent = if i % 2 == 0 { r } else { sub };
            add_file(&m, cs, parent, &format!("f{i}"), format!("shared {}", i % 5).as_bytes());
        }
        add_file(&m, cs, r, "big", &vec![7u8; 300 << 10]);
        let r1 = m.commit().unwrap();
        add_file(&m, cs, sub, "late", b"late bytes");
        m.unlink(r, "f0").unwrap();
        let r2 = m.commit().unwrap();
        add_file(&m, cs, r, "f0", b"new f0");
        m.set_xattr(r, "user.x", b"v").unwrap();
        let r3 = m.commit().unwrap();
        let open_file = put_value(cs, b"an open file, in no root").unwrap();
        (vec![r3, r1, r2, r1], open_file)
    }

    /// The distinct values of the per-root key lists (the mark before #207).
    fn values(cs: &Arc<ChunkStore>, roots: &[ObjectKey], files: &[ObjectKey]) -> BTreeSet<ObjectKey> {
        let mut io = NodeReader(Arc::clone(cs));
        let mut keys: BTreeSet<ObjectKey> = files.iter().copied().collect();
        for r in roots {
            keys.extend(referenced_roots(&mut io, r).unwrap());
            keys.extend(content_keys(&mut io, r).unwrap());
        }
        keys
    }

    /// The temp files of the sorters that are left (they are in `gc` in the
    /// scratch directory of the store, and go when a sorter ends).
    fn tmp_entries(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir.join("local").join("scratch").join("gc")).map(|d| d.count()).unwrap_or(0)
    }

    /// The distinct values that `scrub_objects` opens for `roots` (the
    /// values of every root, no file root), and their distinct objects: the
    /// objects of the values, and the root records and manifest pages (single
    /// objects that the walk gives to the object pass).
    fn scrub_want(cs: &Arc<ChunkStore>, roots: &[ObjectKey]) -> (BTreeSet<ObjectKey>, BTreeSet<ObjectId>) {
        let vals = values(cs, roots, &[]);
        let mut objs: BTreeSet<ObjectId> = vals.iter().flat_map(|k| file_objects(cs, to_id(k)).unwrap()).collect();
        for r in roots {
            for_each_referenced(&mut NodeReader(Arc::clone(cs)), r, &mut |kind, k| {
                if kind == Ref::Object {
                    objs.insert(to_id(&k));
                }
                Ok(())
            })
            .unwrap();
        }
        (vals, objs)
    }

    fn scrub_all(cs: &Arc<ChunkStore>, roots: &[ObjectKey]) -> (ScrubCounts, Vec<ScrubFind>) {
        let mut finds = Vec::new();
        let gc_roots = GcRoots { meta_roots: roots.to_vec(), file_roots: Vec::new() };
        let counts = scrub_objects(cs, &gc_roots, &mut |f| finds.push(f)).unwrap();
        (counts, finds)
    }

    /// Each distinct value is opened once and each distinct object is read
    /// once, and the temp files are removed.
    #[test]
    fn scrub_reads_each_object_once() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (counts, finds) = scrub_all(&cs, &roots);
        assert!(finds.is_empty(), "{finds:?}");
        let (vals, objs) = scrub_want(&cs, &roots);
        assert!(objs.len() > 20, "{} objects", objs.len());
        assert_eq!(counts, ScrubCounts { values: vals.len() as u64, objects: objs.len() as u64 });
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }

    /// Sorters that keep every record in RAM: the same counts, and no temp
    /// directory is made.
    #[test]
    fn scrub_in_ram_gives_the_same_counts_and_makes_no_temp_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cs = Arc::new(ChunkStore::open(dir.path(), crate::refs::options()).unwrap());
        let (roots, _) = build(&cs);
        let (counts, finds) = scrub_all(&cs, &roots);
        assert!(finds.is_empty(), "{finds:?}");
        let (vals, objs) = scrub_want(&cs, &roots);
        assert_eq!(counts, ScrubCounts { values: vals.len() as u64, objects: objs.len() as u64 });
        assert!(!dir.path().join("local").join("scratch").join("gc").exists(), "the temp directory was made");
    }

    /// Flip the first stored byte of the record of `id` in the pack files of
    /// the store in `dir` (a write in place: the store stays open). The table
    /// of a pack has, for each object, its ID, then the offset and the stored
    /// length (4 bytes each, little endian); a copy of the ID that is not such
    /// an entry is skipped. The front is synced first, so the object is in a
    /// pack file and a read goes to the file.
    fn damage_record(cs: &ChunkStore, dir: &std::path::Path, id: &ObjectId) {
        cs.sync().unwrap();
        let mut packs = Vec::new();
        for writer in std::fs::read_dir(dir.join("pack")).unwrap() {
            let writer = writer.unwrap().path();
            if writer.is_dir() {
                packs.extend(std::fs::read_dir(&writer).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()));
            }
        }
        packs.sort();
        for pack in packs {
            let mut bytes = std::fs::read(&pack).unwrap();
            let mut from = 0;
            while let Some(p) = bytes[from..].windows(ID_LEN).position(|w| w == id.0) {
                let entry = from + p;
                from = entry + 1;
                let field = |k: usize| {
                    bytes.get(entry + ID_LEN + k..entry + ID_LEN + k + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
                };
                let (Some(off), Some(stored)) = (field(0), field(4)) else { continue };
                if stored == 0 || off + stored > entry {
                    continue;
                }
                bytes[off] ^= 0x5a;
                std::fs::write(&pack, &bytes).unwrap();
                return;
            }
        }
        panic!("no record of {id:?}");
    }

    /// One flipped byte in one chunk record: exactly one `Bad` find with
    /// that ID, one object fewer, no `Err`.
    #[test]
    fn scrub_finds_one_damaged_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (before, _) = scrub_all(&cs, &roots);
        // The chunk of a file value that the fixture holds (same bytes,
        // same key).
        let value = put_value(&cs, b"shared 3").unwrap();
        let objs = file_objects(&cs, to_id(&value)).unwrap();
        let chunk = *objs.iter().find(|id| **id != to_id(&value)).expect("a chunk of the value");
        damage_record(&cs, dir.path(), &chunk);
        assert!(matches!(cs.read(&chunk), Err(chunk_store::Error::Corrupt(_))), "{:?}", cs.read(&chunk).map(|b| b.len()));
        let (counts, finds) = scrub_all(&cs, &roots);
        assert_eq!(finds.len(), 1, "{finds:?}");
        match &finds[0] {
            ScrubFind::Bad { id, error: chunk_store::Error::Corrupt(_) } => assert_eq!(*id, chunk),
            other => panic!("{other:?}"),
        }
        assert_eq!(counts, ScrubCounts { values: before.values, objects: before.objects - 1 });
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }

    /// A bulk store of 3,000 files, opened with the default sorter sizes,
    /// and the roots of three states: the bulk root, then two commits that
    /// each change one manifest (so the states share all but one path).
    fn shared_states(dir: &std::path::Path) -> (Arc<ChunkStore>, Vec<ObjectKey>) {
        use crate::testkit::{self, BulkSpec};
        let io = Arc::new(Mutex::new(StoreIo::open(dir).unwrap()));
        let spec = BulkSpec { files: 3_000, dirs: 30, xattr_every: 10, refcounts_per_file: 1 };
        let r1 = testkit::bulk_store(&io, &spec).unwrap();
        let cs = Arc::clone(io.lock().unwrap().store());
        let store = DictMetadataStore::load_from_root(io, &r1).unwrap();
        let mut roots = vec![r1];
        for (i, v) in [(7u64, "second"), (2_900, "third")] {
            let key = put_value(&cs, format!("file {i} {v}").as_bytes()).unwrap();
            store.set_manifest(spec.file_ino(i), &[key]).unwrap();
            roots.push(store.commit().unwrap());
        }
        (cs, roots)
    }

    /// Scrub never skips: damage in a node that two roots share is a `Walk`
    /// find for each root, not for the first one only.
    #[test]
    fn scrub_reports_damage_under_a_shared_node_for_every_root() {
        let dir = tempfile::tempdir().unwrap();
        let (cs, states) = shared_states(dir.path());
        let (a, b) = (states[0], states[1]);
        // The edit changes the manifest map only, so the last node of the walk
        // (a node of the directory map) is the same object in both roots.
        let nodes_a = tree_nodes(&mut NodeReader(Arc::clone(&cs)), &a).unwrap();
        let nodes_b = tree_nodes(&mut NodeReader(Arc::clone(&cs)), &b).unwrap();
        let shared = *nodes_a.last().unwrap();
        assert_eq!(Some(&shared), nodes_b.last());
        // It is a leaf of the directory map below an internal root, so a walk
        // that skips shared nodes would reach it through the first root only.
        let dir_root = {
            let rec = crate::store_io::get_object(&cs, &a).unwrap();
            let at = crate::store::root_rec::DIR_DATA;
            to_id(&ObjectKey(rec[at..at + KEY_BYTES].try_into().unwrap()))
        };
        let ctx = prolly::Ctx::uncached(&cs);
        assert!(prolly::height(&ctx, &dir_root).unwrap() >= 2, "the directory map has an internal root");
        assert_ne!(to_id(&shared), dir_root);
        let mut level = None;
        prolly::visit(&ctx, &dir_root, &mut |v| {
            if v.id == to_id(&shared) {
                level = Some(v.level);
            }
            true
        })
        .unwrap();
        assert_eq!(level, Some(0), "the damaged node is a leaf of the directory map");
        damage_record(&cs, dir.path(), &to_id(&shared));
        assert!(matches!(cs.read(&to_id(&shared)), Err(chunk_store::Error::Corrupt(_))));
        let (_, finds) = scrub_all(&cs, &[a, b]);
        let walk_keys: Vec<_> = finds.iter().filter_map(|f| if let ScrubFind::Walk { key, .. } = f { Some(*key) } else { None }).collect();
        assert!(walk_keys.contains(&a), "a Walk find for the first root: {finds:?}");
        assert!(walk_keys.contains(&b), "a Walk find for the second root: {finds:?}");
    }

    /// Review IN-06: a read I/O error during the closure check of a raw-hash
    /// ref is an I/O error (`put_ref` gives `RefChangeError::Store`), not
    /// damaged data (`TargetUnresolved`, "not whole in the store").
    #[test]
    fn verify_closure_keeps_a_read_io_error_an_io_error() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let cs = Arc::new(ChunkStore::on_mem(mem.clone(), crate::refs::options()).unwrap());
        let (roots, _) = build(&cs);
        let root = roots[0];
        cs.sync().unwrap();
        verify_closure(&cs, &root, &root).expect("a whole state verifies");
        mem.fail_reads(true);
        let err = verify_closure(&cs, &root, &root).expect_err("a read fails");
        mem.fail_reads(false);
        assert!(mem.fired(storage::mem_shared::Switch::FailReads) > 0, "the failed pack read was the cause");
        assert!(matches!(err, MetaError::Io(_)), "{err:?}");
    }

    /// Review IN-06 (the rest): a read error in the chunk check of the
    /// closure check is an I/O error too, not a missing chunk. One read
    /// fails, at each point of the check in turn: every error is
    /// `MetaError::Io`, never "missing" (`Corrupted`).
    #[test]
    fn verify_closure_keeps_an_index_read_error_an_io_error() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let cs = Arc::new(ChunkStore::on_mem(mem.clone(), crate::refs::options()).unwrap());
        let (roots, _) = build(&cs);
        let root = roots[0];
        cs.sync().unwrap();
        verify_closure(&cs, &root, &root).expect("a whole state verifies");
        let mut errors = 0;
        for skip in 0..2_000 {
            mem.fail_read_once_after(skip);
            let r = verify_closure(&cs, &root, &root);
            let failed = mem.take_fail_read_once_after().is_none();
            if !failed {
                // The check made fewer reads than `skip`: all points done.
                r.expect("no read failed");
                break;
            }
            if let Err(e) = r {
                errors += 1;
                assert!(matches!(e, MetaError::Io(_)), "read {skip} failed: {e:?}");
            }
        }
        assert!(errors > 0, "some read failed");
        assert!(mem.fired(storage::mem_shared::Switch::FailReadOnce) > 0, "the failed pack read was the cause");
    }

    /// A root that is not in the store: one `Walk` find with its key; the
    /// other roots are still read.
    #[test]
    fn scrub_a_missing_root_is_a_walk_find_and_the_rest_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let cs = open(dir.path());
        let (roots, _) = build(&cs);
        let (want, _) = scrub_all(&cs, &roots);
        let missing = ObjectKey::example(9);
        let with = [&roots[..1], &[missing], &roots[1..]].concat();
        let (counts, finds) = scrub_all(&cs, &with);
        assert_eq!(finds.len(), 1, "{finds:?}");
        match &finds[0] {
            ScrubFind::Walk { key, .. } => assert_eq!(*key, missing),
            other => panic!("{other:?}"),
        }
        assert_eq!(counts, want);
        assert_eq!(tmp_entries(dir.path()), 0, "the temp files are removed");
    }
}
