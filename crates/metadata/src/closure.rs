//! The closure check of a commit (`verify_closure`): every object that the
//! engine collector would keep for it is in the store. `RefMap` runs its form
//! `keep_closure` when it names an older commit of a history (a pin, a tag, a
//! temporary branch): each object is pinned into the writer of the new ref, so
//! a ref never names a commit that lost an object, also while a collector
//! round runs.
//!
//! This is the walk of the old metadata mark, kept for that one use.

use std::sync::Arc;

use chunk_store::{ChunkStore, ObjectId};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetaError;

use crate::store::{for_each_referenced, Ref};
use crate::store_io::{busy_or, to_id, NodeReader};

/// The closure check of a raw-hash ref (protocol C step 3, phase 32): every
/// object that a GC mark of `commit` would keep exists. That is the commit
/// object, the nodes and chunks of its view (a tar view, D-2 of Phase 49),
/// each node of the four map trees, each page of each manifest list,
/// spilled value and content object, and each chunk those list (checked with
/// `ChunkStore::try_contains`: a read of the leaf chunks is not needed and would
/// not show a missing one). An error names the missing object and its value.
/// A read I/O error stays `MetaError::Io` (the walk keeps it too), also an
/// index read error of the chunk check (`ChunkStore::try_contains`).
///
/// It streams: one path of nodes at a time, no list of keys, no sorter, so RAM
/// does not grow with the state.
#[cfg(test)]
pub(crate) fn verify_closure(cs: &Arc<ChunkStore>, commit: &ObjectKey, tree: &ObjectKey) -> Result<(), MetaError> {
    walk_closure(cs, commit, tree, false, &mut |id| cs.try_contains(id))
}

/// The walk of [`verify_closure`], with `keep` called for every object of the
/// closure, also for each node that the walk read (the commit object, the root
/// record, the map nodes, the manifest pages and the nodes of the view). `keep` says whether the
/// object is there. `RefMap` pins each object with it into the writer of the
/// new ref, so each one counts as a hit of that writer, and the collector keeps
/// its pack until the ref has it (WR-03 of the Phase 41 review).
pub(crate) fn keep_closure(
    cs: &Arc<ChunkStore>,
    commit: &ObjectKey,
    tree: &ObjectKey,
    keep: &mut dyn FnMut(&ObjectId) -> chunk_store::Result<bool>,
) -> Result<(), MetaError> {
    walk_closure(cs, commit, tree, true, keep)
}

/// Says whether one object is there.
type Present<'a> = dyn FnMut(&ObjectId) -> chunk_store::Result<bool> + 'a;

fn walk_closure(cs: &Arc<ChunkStore>, commit: &ObjectKey, tree: &ObjectKey, every: bool, present: &mut Present<'_>) -> Result<(), MetaError> {
    check_object(present, commit)?;
    let view = view_of(cs, commit)?;
    if every {
        check_object(present, tree)?;
    }
    // The view is a strong link of the commit, as the tree is (D-2 of Phase 49).
    if let Some(v) = view {
        check_value(cs, &v.root, present).map_err(|e| match e {
            MetaError::Corrupted(m) => MetaError::Corrupted(format!("the tar view of commit {}: {m}", commit.to_hex())),
            e => e,
        })?;
    }
    check_tree(cs, tree, every, present)
}

/// The view of the commit `commit`, from its object. A read I/O error stays
/// `MetaError::Io`.
fn view_of(cs: &ChunkStore, commit: &ObjectKey) -> Result<Option<crate::commit::View>, MetaError> {
    let bytes = crate::store_io::get_object(cs, commit).map_err(|e| {
        busy_or(e, |e| match e {
            chunk_store::Error::Io(e) => MetaError::Io(e),
            e => MetaError::Corrupted(format!("commit {}: {e}", commit.to_hex())),
        })
    })?;
    let c = crate::commit::Commit::decode(&bytes).map_err(|e| MetaError::Corrupted(format!("commit {}: {e}", commit.to_hex())))?;
    Ok(c.view)
}

/// The one object `key` (a commit) is in the store.
fn check_object(present: &mut Present<'_>, key: &ObjectKey) -> Result<(), MetaError> {
    match present(&to_id(key)) {
        Ok(true) => Ok(()),
        Ok(false) => Err(MetaError::Corrupted(format!("object {} is missing", key.to_hex()))),
        Err(e) => Err(busy_or(e, |e| match e {
            chunk_store::Error::Io(e) => MetaError::Io(e),
            e => MetaError::Corrupted(format!("object {}: {e}", key.to_hex())),
        })),
    }
}

/// The walk of [`verify_closure`] on the root record `tree`. The root record,
/// the map nodes and the manifest pages are read by the walk; with `every`
/// each of them is given to `present` too.
fn check_tree(cs: &Arc<ChunkStore>, tree: &ObjectKey, every: bool, present: &mut Present<'_>) -> Result<(), MetaError> {
    // A manifest or content key often repeats on the next entry.
    let mut last: Option<ObjectKey> = None;
    for_each_referenced(&mut NodeReader(Arc::clone(cs)), tree, &mut |r, k| match r {
        // The walk loaded this node, so it exists.
        Ref::Tree | Ref::Object if every => check_object(present, &k),
        Ref::Tree | Ref::Object => Ok(()),
        Ref::Node | Ref::Content => {
            if last == Some(k) {
                return Ok(());
            }
            check_value(cs, &k, present)?;
            last = Some(k);
            Ok(())
        }
    })
}

/// The objects of the file value `key` (its nodes and chunks) are all in the
/// store.
fn check_value(cs: &ChunkStore, key: &ObjectKey, present: &mut Present<'_>) -> Result<(), MetaError> {
    let mut missing = None;
    let mut failed = None;
    chunk_store::file::for_each_file_object(cs, to_id(key), |id| {
        if missing.is_some() || failed.is_some() {
            return;
        }
        match present(&id) {
            Ok(true) => {}
            Ok(false) => missing = Some(id),
            Err(e) => failed = Some(e),
        }
    })
    .and_then(|()| failed.map_or(Ok(()), Err))
    .map_err(|e| {
        // A busy store is `Busy`. A read I/O error, also one of the index,
        // is not a lost object.
        busy_or(e, |e| match e {
            chunk_store::Error::Io(e) => MetaError::Io(e),
            e => MetaError::Corrupted(format!("object {}: {e}", key.to_hex())),
        })
    })?;
    match missing {
        Some(id) => Err(MetaError::Corrupted(format!("object {id:?} of value {} is missing", key.to_hex()))),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use slicefs_traits::metadata::{InodeMeta, MetadataStore};

    use super::*;
    use crate::commit::{Commit, View, VIEW_TAR_V1};
    use crate::store::DictMetadataStore;
    use crate::store_io::{put_object, put_value, StoreIo};

    /// A commit object of the tree `tree` with `view`.
    fn commit_of(cs: &ChunkStore, tree: ObjectKey, view: Option<ObjectKey>) -> ObjectKey {
        let view = view.map(|root| View { kind: VIEW_TAR_V1, root });
        let c = Commit { tree, parents: vec![], time: 1, node: [1; 16], message: None, view };
        put_object(cs, crate::kinds::K_COMMIT, &c.encode()).unwrap()
    }

    fn add_file(m: &DictMetadataStore, cs: &ChunkStore, parent: u64, name: &str, bytes: &[u8]) {
        let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        m.link(parent, name, ino).unwrap();
        let key = put_value(cs, bytes).unwrap();
        m.set_manifest(ino, &[key]).unwrap();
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

    /// Review IN-06: a read I/O error during the closure check of a raw-hash
    /// ref is an I/O error (`put_ref` gives `RefChangeError::Store`), not
    /// damaged data (`TargetUnresolved`, "not whole in the store").
    #[test]
    fn verify_closure_keeps_a_read_io_error_an_io_error() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let cs = Arc::new(ChunkStore::on_mem(mem.clone(), crate::refs::options()).unwrap());
        let (roots, _) = build(&cs);
        let root = roots[0];
        let commit = commit_of(&cs, root, None);
        cs.sync().unwrap();
        verify_closure(&cs, &commit, &root).expect("a whole state verifies");
        mem.fail_reads(true);
        let err = verify_closure(&cs, &commit, &root).expect_err("a read fails");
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
        let commit = commit_of(&cs, root, None);
        cs.sync().unwrap();
        verify_closure(&cs, &commit, &root).expect("a whole state verifies");
        let mut errors = 0;
        for skip in 0..2_000 {
            mem.fail_read_once_after(skip);
            let r = verify_closure(&cs, &commit, &root);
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

    /// A `Refs` with no links: a node may name a chunk that the store does
    /// not have.
    struct NoLinks;

    impl storage_engine::Refs for NoLinks {
        fn refs(&self, _kind: u8, _data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
            Ok(Vec::new())
        }
    }

    /// D-2 of Phase 49: the closure check walks the view of a commit. A whole
    /// view verifies; a view that names a chunk the store does not have is
    /// reported by the key of that chunk, with the view named.
    #[test]
    fn verify_closure_reports_a_missing_view_chunk() {
        let opts = chunk_store::Options { refs: Some(Arc::new(NoLinks)), ..crate::refs::options() };
        let cs = Arc::new(ChunkStore::on_mem(Arc::new(storage::mem_shared::MemShared::new()), opts).unwrap());
        let other = ChunkStore::on_mem(Arc::new(storage::mem_shared::MemShared::new()), chunk_store::Options::default()).unwrap();
        let (roots, _) = build(&cs);
        let root = roots[0];
        let whole = {
            let mut w = chunk_store::file::FileWriter::new();
            w.write(&cs, b"a whole view").unwrap();
            crate::store_io::to_key(w.finish(&cs).unwrap())
        };
        let lost = other.put(b"a chunk of another store").unwrap();
        let broken = {
            let mut w = chunk_store::file::FileWriter::new();
            w.write(&cs, b"a header").unwrap();
            w.push_chunk(&cs, lost, 24).unwrap();
            crate::store_io::to_key(w.finish(&cs).unwrap())
        };
        assert!(!cs.contains(&lost));
        let good = commit_of(&cs, root, Some(whole));
        verify_closure(&cs, &good, &root).expect("a whole view verifies");
        let bad = commit_of(&cs, root, Some(broken));
        let err = verify_closure(&cs, &bad, &root).expect_err("a chunk of the view is missing");
        let text = err.to_string();
        assert!(matches!(err, MetaError::Corrupted(_)), "{err:?}");
        assert!(text.contains(&format!("{lost:?}")) && text.contains("is missing"), "{text}");
        assert!(text.contains(&format!("the tar view of commit {}", bad.to_hex())), "{text}");
    }
}
