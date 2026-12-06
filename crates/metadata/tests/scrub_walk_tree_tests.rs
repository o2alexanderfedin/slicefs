//! The scrub walk on real SliceFS trees (plan 41-22): the five maps, the
//! manifest pages and the SFM1 nodes of files, linked by `SliceRefs`. The walk
//! must read the same objects as the engine's own walk (`storage_engine::walk`,
//! which keeps a set of every id and so is only a test oracle here).

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use chunk_store::file::FileWriter;
use chunk_store::{ChunkStore, ObjectId, Options};
use metadata::kinds::{K_CHUNK, K_MAP_DIR, K_MANIFEST_PAGE, K_ROOT, K_SFM};
use metadata::refs::SliceRefs;
use metadata::scrub_walk::{Finding, Problem, scrub_commit};
use metadata::store::DictMetadataStore;
use metadata::store_io::{StoreIo, to_id, to_key};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::mem_shared::MemShared;
use storage::SharedPacks;
use storage_engine::{Reader, Store};

fn xorshift(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// A tag `t` on a root record that has directories, files of several chunks,
/// two files with the same content, and a spilled xattr.
fn store_with_tree() -> (Arc<MemShared>, Store, tempfile::TempDir) {
    let mem = Arc::new(MemShared::new());
    let scratch = tempfile::tempdir().unwrap();
    let store = Store::new(mem.clone(), mem.clone(), scratch.path().join("engine"));
    let front = Arc::new(ChunkStore::new(store.clone(), Options { refs: Some(Arc::new(SliceRefs)), ..Options::default() }).unwrap());
    let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&front))));
    let meta = DictMetadataStore::new(Arc::clone(&io));
    for d in 0..6u64 {
        let dir = meta.create_directory(1, &format!("d{d}"), &InodeMeta::new_directory(0, 0, 0, 0o755)).unwrap();
        for k in 0..8u64 {
            let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
            meta.link(dir, &format!("f{k}"), ino).unwrap();
            // Every fourth file has the content of the file before it.
            let seed = d * 8 + k - (k % 4 == 3) as u64;
            let mut w = FileWriter::new();
            w.write(&front, &xorshift(seed, 20_000 + (seed as usize % 5) * 30_000)).unwrap();
            let key = to_key(w.finish(&front).unwrap());
            meta.set_manifest(ino, &[key]).unwrap();
            meta.increment_refcount(&key);
            if k == 0 {
                meta.set_xattr(ino, "user.big", &xorshift(900 + d, 40_000)).unwrap();
            }
        }
    }
    let root = meta.commit().unwrap();
    front.publish_tag("t", to_id(&root), K_ROOT).unwrap();
    front.sync().unwrap();
    front.close().unwrap();
    (mem, store, scratch)
}

fn scrub(store: &Store, scratch: &std::path::Path) -> (metadata::scrub_walk::ScrubCounts, Vec<Finding>) {
    let r = Reader::open_tag(store, "t", true).unwrap();
    let mut found = Vec::new();
    let counts = scrub_commit(&r, &SliceRefs, &scratch.join("scrub"), &mut |f| found.push(f)).unwrap();
    r.close().unwrap();
    (counts, found)
}

#[test]
fn the_walk_reads_the_same_objects_as_the_engine_walk() {
    let (_mem, store, scratch) = store_with_tree();
    let r = Reader::open_tag(&store, "t", false).unwrap();
    let mut oracle = BTreeSet::new();
    storage_engine::walk(&r, &SliceRefs, &mut |id, _, _| {
        oracle.insert(*id);
        Ok(())
    })
    .unwrap();
    assert!(oracle.len() > 100, "{} objects", oracle.len());
    let (counts, found) = scrub(&store, scratch.path());
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(counts.objects(), oracle.len() as u64);
}

/// Flips a byte in the stored form of `id`, in the pack that has it. The table
/// of a pack has, for each object, its ID, then the offset and the stored length
/// (4 bytes each, little endian); a copy of the ID that is no such entry is
/// skipped.
fn damage(mem: &MemShared, id: &ObjectId) {
    let mut names = Vec::new();
    mem.each(&mut |l| {
        names.push((l.name, l.len));
        Ok(())
    })
    .unwrap();
    for (name, len) in names {
        let mut bytes = vec![0; len as usize];
        assert_eq!(mem.read(name, 0, &mut bytes).unwrap(), bytes.len());
        let mut from = 0;
        while let Some(p) = bytes[from..].windows(id.0.len()).position(|w| w == id.0) {
            let entry = from + p;
            from = entry + 1;
            let field = |k: usize| bytes.get(entry + id.0.len() + k..entry + id.0.len() + k + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
            let (Some(off), Some(stored)) = (field(0), field(4)) else { continue };
            if stored == 0 || off + stored > entry {
                continue;
            }
            mem.damage(name, off as u64);
            return;
        }
    }
    panic!("no record of {id:?}");
}

/// A flipped byte in one chunk: that chunk is a bad object, named once, and the
/// rest is read. A flipped byte in a map node hides the objects below it, and
/// is one bad object too.
#[test]
fn damage_in_a_pack_is_found_once_and_the_rest_is_read() {
    let (mem, store, scratch) = store_with_tree();
    let r = Reader::open_tag(&store, "t", false).unwrap();
    let mut by_kind: std::collections::BTreeMap<u8, ObjectId> = Default::default();
    storage_engine::walk(&r, &SliceRefs, &mut |id, kind, _| {
        by_kind.entry(kind).or_insert(*id);
        Ok(())
    })
    .unwrap();
    drop(r);
    let (clean, found) = scrub(&store, scratch.path());
    assert!(found.is_empty());
    for kind in [K_CHUNK, K_MAP_DIR, K_MANIFEST_PAGE, K_SFM] {
        let id = by_kind[&kind];
        damage(&mem, &id);
        let (counts, found) = scrub(&store, scratch.path());
        assert_eq!(found.len(), 1, "kind {kind}: {found:?}");
        assert_eq!((found[0].id, found[0].kind, found[0].problem), (id, kind, Problem::Damaged), "{found:?}");
        assert!(counts.objects() < clean.objects(), "kind {kind}: {counts:?} against {clean:?}");
        // Put it back: the same flip again.
        damage(&mem, &id);
    }
}
