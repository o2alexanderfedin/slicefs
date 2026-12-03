//! One root function for every GC path (GC-01, CMT-03): a store with a branch,
//! a tag, a pin and a temporary branch keeps the files of every ref through
//! the online GC, its partitioned fallback, the offline GC (also full and
//! partitioned) and scrub. A deleted ref frees its data at the next GC, a ref
//! change is not hidden by the online skip, a registry that did not load stops
//! every reader, and GC never follows a commit's parents. No FUSE mount.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use chunk_store::{ChunkStore, NoPacer, ObjectId};
use metadata::commit::read_commit;
use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::segment::{scan_store, RootState, SegmentEntry, SegmentWriter};
use metadata::store::DictMetadataStore;
use metadata::store_io::{get_value, NodeReader, StoreIo};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::{content, gc, mount, online_gc, scrub, seed, stats};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

fn data(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n).map(|_| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; x as u8 }).collect()
}

fn next_segment(store: &Path) -> u64 {
    std::fs::read_dir(store.join("segments"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().to_string_lossy().to_string();
            n.strip_prefix("segment-")?.strip_suffix(".seg")?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

/// Open the store as a mount does (attached to its default branch), with a
/// write log per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, bytes).unwrap();
    fs.test_release(ino, fh).unwrap();
}

fn ref_id(n: u8) -> RefId {
    RefId::new_v7(1_700_000_000_000 + n as u64, [n; 10])
}

fn put_at_head(fs: &SliceFsFilesystem, id: RefId, kind: RefKind, name: &str) {
    let entry = RefEntry {
        id,
        kind,
        target: fs.meta().head_commit().unwrap(),
        created_at: 1_700_000_000,
        parent: None,
        props: BTreeMap::from([("name".to_owned(), name.to_owned())]),
    };
    fs.meta().put_ref(entry).unwrap();
}

/// The files that each ref's tree must hold.
type Expect = Vec<(RefId, Vec<(&'static str, Vec<u8>)>)>;

struct Fixture {
    _dir: TempDir,
    store: PathBuf,
    expect: Expect,
    tag: RefId,
    pin: RefId,
    /// The commit of the Temp ref.
    temp_commit: ObjectKey,
    /// The commit the seed made.
    seed_commit: ObjectKey,
    /// The parent of the head: no ref names it.
    unreferenced_parent: ObjectKey,
}

/// A seeded store with a Tag, a Pin and a Temp, each on a commit whose tree
/// holds one file (`tag.bin`, `pin.bin`, `temp.bin`) that no later tree
/// holds. The default branch holds `seed.txt` and `last.txt`, and its head
/// follows a commit that no ref names. The file system is open.
fn build() -> (Fixture, SliceFsFilesystem) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed bytes").unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&store, &src, None).unwrap();
    let seed_commit = scan_store(&store.join("segments")).unwrap().head.unwrap().commit;

    let fs = open_fs(&store);
    let (tag, pin, temp) = (ref_id(1), ref_id(2), ref_id(3));
    let (tag_bytes, pin_bytes, temp_bytes) = (data(1, 300 << 10), data(2, 300 << 10), data(3, 300 << 10));

    write_file(&fs, "tag.bin", &tag_bytes);
    fs.meta().commit_head().unwrap();
    put_at_head(&fs, tag, RefKind::Tag, "v1");

    fs.simulate_unlink(1, "tag.bin").unwrap();
    write_file(&fs, "pin.bin", &pin_bytes);
    fs.meta().commit_head().unwrap();
    put_at_head(&fs, pin, RefKind::Pin, "pin");

    fs.simulate_unlink(1, "pin.bin").unwrap();
    write_file(&fs, "temp.bin", &temp_bytes);
    fs.meta().commit_head().unwrap();
    put_at_head(&fs, temp, RefKind::Temp, "scratch");
    let temp_commit = fs.meta().head_commit().unwrap();

    fs.simulate_unlink(1, "temp.bin").unwrap();
    let unreferenced_parent = fs.meta().commit_head().unwrap();
    write_file(&fs, "last.txt", b"last bytes");
    let head = fs.meta().commit_head().unwrap();
    assert_ne!(head, unreferenced_parent);

    // The guard: one ref of each kind, the default branch on the head.
    let reg = fs.meta().registry();
    let count = |k: RefKind| reg.iter().filter(|e| e.kind == k).count();
    assert_eq!((count(RefKind::Branch), count(RefKind::Tag), count(RefKind::Pin), count(RefKind::Temp)), (1, 1, 1, 1));
    let default = reg.default_ref().expect("a default branch");
    assert_eq!(reg.get(&default).unwrap().target, head);
    assert_eq!(reg.len(), 4);

    let seed_file = ("seed.txt", b"seed bytes".to_vec());
    let expect: Expect = vec![
        (default, vec![seed_file.clone(), ("last.txt", b"last bytes".to_vec())]),
        (tag, vec![seed_file.clone(), ("tag.bin", tag_bytes)]),
        (pin, vec![seed_file.clone(), ("pin.bin", pin_bytes)]),
        (temp, vec![seed_file, ("temp.bin", temp_bytes)]),
    ];
    (Fixture { _dir: dir, store, expect, tag, pin, temp_commit, seed_commit, unreferenced_parent }, fs)
}

/// The tree of the commit `commit`, as a read-only metadata store.
fn tree_of(cs: &Arc<ChunkStore>, store: &Path, commit: &ObjectKey) -> DictMetadataStore {
    let mut io = NodeReader(Arc::clone(cs));
    let tree = read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(StoreIo::new(store, Arc::clone(cs))));
    DictMetadataStore::load_from_root(sio, &tree).unwrap()
}

/// Every ref of `expect` is in `registry`, its commit reads back, and each
/// file of its tree reads back with the bytes it was written with.
fn assert_refs_intact(cs: &Arc<ChunkStore>, store: &Path, registry: &Registry, expect: &Expect) {
    for (id, files) in expect {
        let entry = registry.get(id).unwrap_or_else(|| panic!("ref {id} is gone"));
        let meta = tree_of(cs, store, &entry.target);
        for (name, want) in files {
            let ino = meta.lookup(1, name).unwrap_or_else(|e| panic!("ref {id}: {name}: {e:?}"));
            let manifest = meta.get_manifest(ino).unwrap();
            let got = content::get_all(cs, &manifest[0]).unwrap_or_else(|| panic!("ref {id}: {name}: content gone"));
            assert!(got == *want, "ref {id}: {name}: {} bytes back, want {}", got.len(), want.len());
        }
    }
}

/// [`assert_refs_intact`] on the closed store, read from disk.
fn assert_intact_offline(fx: &Fixture) {
    let cs = content::open_read_only(&fx.store).unwrap();
    let registry = scan_store(&fx.store.join("segments")).unwrap().registry;
    assert_refs_intact(&cs, &fx.store, &registry, &fx.expect);
}

#[test]
fn every_gc_path_keeps_every_ref() {
    let (fx, fs) = build();
    let cs = Arc::clone(fs.content());
    let stop = AtomicBool::new(false);
    let online = |fs: &SliceFsFilesystem| assert_refs_intact(&cs, &fx.store, &fs.meta().registry(), &fx.expect);

    // The online GC, exact.
    fs.gc_online(&stop).unwrap().expect("not stopped");
    online(&fs);

    // The online partitioned shape: both lists of `gc_roots`.
    fs.meta().commit().unwrap();
    let mut start = || {
        let boundary = cs.gc_begin().map_err(|e| e.to_string())?;
        let roots = fs.meta().gc_roots().map_err(|e| e.to_string())?;
        Ok((roots.meta_roots, roots.file_roots, boundary))
    };
    metadata::gc::run_partitioned(&cs, &mut start, &stop, &NoPacer, &NoPacer).unwrap().expect("not stopped");
    online(&fs);
    drop(cs);
    close_fs(fs);
    assert_intact_offline(&fx);

    // The offline GC, normal and full.
    gc::gc_report(&fx.store, false).unwrap();
    assert_intact_offline(&fx);
    gc::gc_report(&fx.store, true).unwrap();
    assert_intact_offline(&fx);

    // The offline partitioned GC.
    {
        let mut io = content::store_io(&fx.store).unwrap();
        let state = scan_store(&fx.store.join("segments")).unwrap();
        let roots = state.gc_roots(&mut io).unwrap();
        assert_eq!(roots.file_roots.len(), 4, "one commit for each ref, the head among them");
        let cs = Arc::clone(io.store());
        gc::gc_partitioned(&cs, &roots).unwrap();
        cs.close().unwrap();
    }
    assert_intact_offline(&fx);

    // Scrub finds nothing, and verifies the commit objects too.
    let report = scrub::scrub(&fx.store, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
}

/// GC-01: rehash rewrites the tree and the commit of a branch, a tag, a pin
/// and a temp ref; every ref is intact and every live object has the target
/// hash.
#[test]
fn rehash_keeps_every_ref() {
    let (fx, fs) = build();
    close_fs(fs);
    let state = scan_store(&fx.store.join("segments")).unwrap();
    let old_targets: Vec<ObjectKey> = state.registry.iter().map(|e| e.target).collect();
    let tags = |store: &Path| -> std::collections::BTreeSet<u8> {
        let mut io = content::store_io_read_only(store).unwrap();
        let cs = Arc::clone(io.store());
        let roots = scan_store(&store.join("segments")).unwrap().gc_roots(&mut io).unwrap();
        let mut ids = Vec::new();
        for c in &roots.file_roots {
            ids.extend(chunk_store::file::file_objects(&cs, content::to_id(c)).unwrap());
        }
        for r in &roots.meta_roots {
            let mut keys = metadata::store::referenced_roots(&mut io, r).unwrap();
            keys.extend(metadata::store::content_keys(&mut io, r).unwrap());
            for k in keys.iter().filter(|k| **k != ObjectKey::ZERO) {
                ids.extend(chunk_store::file::file_objects(&cs, content::to_id(k)).unwrap());
            }
            ids.extend(metadata::store::tree_nodes(&mut io, r).unwrap().iter().map(content::to_id));
        }
        ids.iter().map(ObjectId::tag).collect()
    };
    assert_eq!(tags(&fx.store), std::collections::BTreeSet::from([0x1e]));

    slicefs_cli::rehash::rehash_report_with(&slicefs_cli::rehash::RehashArgs::new(&fx.store, "sha256", false), &mut |_| {}).unwrap();

    assert_eq!(tags(&fx.store), std::collections::BTreeSet::from([0x12]), "every live object has the target hash");
    let after = scan_store(&fx.store.join("segments")).unwrap();
    assert_eq!(after.registry.len(), 4);
    assert_eq!(after.registry.default_ref(), state.registry.default_ref());
    for e in after.registry.iter() {
        let old = state.registry.get(&e.id).expect("the same refs");
        assert_eq!((e.kind, &e.props), (old.kind, &old.props));
        assert!(!old_targets.contains(&e.target), "ref {} names a new commit", e.id);
    }
    assert_intact_offline(&fx);
    let report = scrub::scrub(&fx.store, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
    drop(mount::load_store(&fx.store, WalConfig::PerOp, None).expect("a mount accepts the store"));
}

/// The objects of the value of `name` in the tree of the commit of `id`.
fn objects_of(cs: &Arc<ChunkStore>, store: &Path, registry: &Registry, id: &RefId, name: &str) -> Vec<ObjectId> {
    let meta = tree_of(cs, store, &registry.get(id).unwrap().target);
    let ino = meta.lookup(1, name).unwrap();
    let manifest = meta.get_manifest(ino).unwrap();
    chunk_store::file::file_objects(cs, content::to_id(&manifest[0])).unwrap()
}

#[test]
fn deleting_a_ref_frees_its_unique_objects() {
    let (fx, fs) = build();
    let cs = Arc::clone(fs.content());
    let stop = AtomicBool::new(false);
    fs.gc_online(&stop).unwrap().expect("not stopped");
    let tag_objects = objects_of(&cs, &fx.store, &fs.meta().registry(), &fx.tag, "tag.bin");
    assert!(tag_objects.len() > 10, "{}", tag_objects.len());
    assert!(tag_objects.iter().all(|id| cs.read(id).is_ok()));
    let before = cs.stats().objects;

    assert!(fs.meta().del_ref(&fx.tag).unwrap());
    fs.gc_online(&stop).unwrap().expect("not stopped");

    assert!(cs.stats().objects < before, "{} objects before, {} after", before, cs.stats().objects);
    assert!(tag_objects.iter().all(|id| cs.read(id).is_err()), "a chunk of the deleted tag is still there");
    let rest: Expect = fx.expect.iter().filter(|(id, _)| *id != fx.tag).cloned().collect();
    assert_refs_intact(&cs, &fx.store, &fs.meta().registry(), &rest);
}

#[test]
fn a_ref_change_is_not_hidden_by_the_skip() {
    let (fx, fs) = build();
    let cs = Arc::clone(fs.content());
    let stop = AtomicBool::new(false);
    fs.gc_online(&stop).unwrap().expect("not stopped");
    let pin_objects = objects_of(&cs, &fx.store, &fs.meta().registry(), &fx.pin, "pin.bin");
    let (last_root, last_epoch) = (fs.meta().current_root(), fs.meta().registry_epoch());
    let unchanged = |fs: &SliceFsFilesystem| {
        online_gc::is_unchanged(
            last_root,
            last_epoch,
            fs.meta().current_root(),
            fs.meta().registry_epoch(),
            fs.meta().has_uncommitted_changes(),
        )
    };
    assert!(unchanged(&fs), "nothing changed yet");

    // No file change: only a ref goes.
    assert!(fs.meta().del_ref(&fx.pin).unwrap());
    assert!(!unchanged(&fs), "the epoch must end the skip");

    fs.gc_online(&stop).unwrap().expect("not stopped");
    assert!(pin_objects.iter().all(|id| cs.read(id).is_err()), "the pin file was not freed");
}

/// The skip state that a GC records is the state when it took its roots:
/// a ref change after that, during the GC, ends the skip (review WR-06).
#[test]
fn a_ref_change_during_a_gc_is_not_hidden_by_the_skip() {
    let (fx, fs) = build();
    let (gc, boundary) = fs.gc_start().unwrap();
    // The GC has its roots; the pin goes before its mark and sweep.
    assert!(fs.meta().del_ref(&fx.pin).unwrap());
    fs.gc_content(&gc, boundary, &AtomicBool::new(false)).unwrap().expect("not stopped");
    let (last_root, last_epoch) = fs.take_gc_roots_at().expect("the GC took its roots");
    assert!(
        !online_gc::is_unchanged(
            last_root,
            last_epoch,
            fs.meta().current_root(),
            fs.meta().registry_epoch(),
            fs.meta().has_uncommitted_changes(),
        ),
        "the pin went after the roots were taken: the next GC must run"
    );
    assert_eq!(fs.take_gc_roots_at(), None, "taken once");
}

/// One GC run can take its roots more than once (the exact try, then each
/// part of the partitioned fallback). The state kept is the first: a ref
/// change between two takes ends the skip.
#[test]
fn a_ref_change_between_two_root_takes_of_one_run_is_not_hidden() {
    let (fx, fs) = build();
    let stop = AtomicBool::new(false);
    let (gc, boundary) = fs.gc_start().unwrap();
    fs.gc_content(&gc, boundary, &stop).unwrap().expect("not stopped");
    assert!(fs.meta().del_ref(&fx.pin).unwrap());
    let (gc, boundary) = fs.gc_start().unwrap();
    fs.gc_content(&gc, boundary, &stop).unwrap().expect("not stopped");
    let (last_root, last_epoch) = fs.take_gc_roots_at().expect("the GC took its roots");
    assert!(!online_gc::is_unchanged(
        last_root,
        last_epoch,
        fs.meta().current_root(),
        fs.meta().registry_epoch(),
        fs.meta().has_uncommitted_changes(),
    ));
}

/// Refs change while a GC runs: a tag is made (on a commit with a new file),
/// the pin moves to the commit of the tag, and the temp ref goes. The head
/// moves too (the new file is removed again). Returns the new tag and the
/// expectation for the registry after the change: every ref of `fx.expect`
/// but the temp ref, the pin on the files of the tag, and the new tag.
fn churn_refs(fs: &SliceFsFilesystem, fx: &Fixture) -> (RefId, Expect) {
    let made = ref_id(40);
    let made_bytes = data(40, 300 << 10);
    write_file(fs, "made.bin", &made_bytes);
    fs.meta().commit_head().unwrap();
    put_at_head(fs, made, RefKind::Tag, "made");
    fs.simulate_unlink(1, "made.bin").unwrap();
    fs.meta().commit_head().unwrap();

    // The pin moves to a commit that a ref already names: the free path.
    let registry = fs.meta().registry();
    let tag_target = registry.get(&fx.tag).unwrap().target;
    let pin = registry.get(&fx.pin).unwrap().clone();
    fs.meta().put_ref(RefEntry { target: tag_target, ..pin }).unwrap();
    assert!(fs.meta().del_ref(&ref_id(3)).unwrap(), "the temp ref goes");

    let files = |id: RefId| fx.expect.iter().find(|(i, _)| *i == id).unwrap().1.clone();
    let mut after: Expect = fx.expect.iter().filter(|(id, _)| *id != ref_id(3) && *id != fx.pin).cloned().collect();
    after.push((fx.pin, files(fx.tag)));
    after.push((made, vec![("seed.txt", b"seed bytes".to_vec()), ("last.txt", b"last bytes".to_vec()), ("made.bin", made_bytes)]));
    (made, after)
}

/// Both ends of a run that changed refs: the refs that the registry had when
/// the run began read back (the temp ref, the old pin target and the old
/// head included), and so do the refs the registry holds after it, on the
/// open store and then on the closed store read from disk.
fn assert_run_lost_nothing(fs: SliceFsFilesystem, fx: &Fixture, captured: &Registry, after: &Expect) {
    let cs = Arc::clone(fs.content());
    assert_refs_intact(&cs, &fx.store, captured, &fx.expect);
    assert_refs_intact(&cs, &fx.store, &fs.meta().registry(), after);
    drop(cs);
    close_fs(fs);
    let cs = content::open_read_only(&fx.store).unwrap();
    let registry = scan_store(&fx.store.join("segments")).unwrap().registry;
    assert_eq!(registry.get(&ref_id(3)), None, "the temp ref is gone");
    assert_refs_intact(&cs, &fx.store, &registry, after);
}

/// GC-02: refs made, moved and deleted between the start of an exact online
/// GC and its mark lose nothing of the registry the start captured, nor of
/// the registry after the run.
#[test]
fn refs_made_moved_and_deleted_during_an_online_gc_lose_nothing() {
    let (fx, fs) = build();
    let captured = fs.meta().registry();
    let epoch = fs.meta().registry_epoch();
    let (gc, boundary) = fs.gc_start().unwrap();
    let (_made, after) = churn_refs(&fs, &fx);
    fs.gc_content(&gc, boundary, &AtomicBool::new(false)).unwrap().expect("not stopped");
    assert_eq!(fs.take_gc_roots_at().map(|(_, e)| e), Some(epoch), "the epoch of the capture, not of the end");
    assert_run_lost_nothing(fs, &fx, &captured, &after);
}

/// GC-02: the same changes between the parts of a partitioned GC of 2 and of
/// 3 parts. The first capture is the floor of the run: the deleted temp ref
/// and the old pin target stay until the run ends, and the tag made between
/// the parts (below the boundary of part 2) is rooted by the current registry.
#[test]
fn refs_made_moved_and_deleted_between_parts_lose_nothing() {
    for parts in [2u32, 3] {
        let (fx, fs) = build();
        let captured = fs.meta().registry();
        let epoch = fs.meta().registry_epoch();
        let mut calls = 0;
        let mut after = None;
        let stop = AtomicBool::new(false);
        let mut before_part = || {
            calls += 1;
            if calls == 2 {
                after = Some(churn_refs(&fs, &fx).1);
            }
        };
        fs.test_gc_partitioned(parts, &stop, &mut before_part).unwrap().expect("not stopped");
        assert_eq!(calls, parts, "one start for each part");
        assert_eq!(fs.take_gc_roots_at().map(|(_, e)| e), Some(epoch), "{parts} parts: the first capture is kept");
        assert_run_lost_nothing(fs, &fx, &captured, &after.expect("the change ran between the parts"));
    }
}

/// File name and size of everything under `dir`.
fn listing(dir: &Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let m = std::fs::metadata(&p).unwrap();
            if m.is_dir() {
                todo.push(p);
            } else {
                out.insert(p.strip_prefix(dir).unwrap().display().to_string(), m.len());
            }
        }
    }
    out
}

#[test]
fn a_bad_registry_refuses_every_reader() {
    let (fx, fs) = build();
    close_fs(fs);
    // A last segment with a CRC-valid RefPut whose kind byte is 9.
    let entry = RefEntry {
        id: ref_id(9),
        kind: RefKind::Tag,
        target: fx.temp_commit,
        created_at: 1,
        parent: None,
        props: BTreeMap::new(),
    };
    let mut bytes = entry.encode();
    bytes[16] = 9; // the kind byte follows the 16-byte id
    let id = next_segment(&fx.store);
    let mut w = SegmentWriter::new(&fx.store.join("segments").join(format!("segment-{id:06}.seg")), id).unwrap();
    w.write_entry(&SegmentEntry::RefPut(bytes)).unwrap();
    w.close().unwrap();

    let (packs, segs) = (listing(&fx.store.join("packs")), listing(&fx.store.join("segments")));
    assert!(mount::load_store(&fx.store, WalConfig::PerOp, None).is_err(), "mount");
    assert!(gc::gc_report(&fx.store, false).is_err(), "gc");
    assert!(gc::gc_report(&fx.store, true).is_err(), "gc --full");
    assert!(scrub::scrub(&fx.store, false).is_err(), "scrub");
    assert!(stats::store_stats(&fx.store).is_err(), "stats");
    assert_eq!(listing(&fx.store.join("packs")), packs, "packs/ is unchanged");
    assert_eq!(listing(&fx.store.join("segments")), segs, "segments/ is unchanged");
}

#[test]
fn a_ref_whose_commit_is_gone_stops_the_gc_and_deletes_nothing() {
    let (fx, fs) = build();
    close_fs(fs);
    // A ref on a commit that no object holds. `put_ref` refuses it, so a
    // root record that holds it is written (as damage or an old build would).
    let ghost = RefEntry {
        id: ref_id(8),
        kind: RefKind::Tag,
        target: ObjectKey::example(4242),
        created_at: 1,
        parent: None,
        props: BTreeMap::new(),
    };
    let segs = fx.store.join("segments");
    let state = scan_store(&segs).unwrap();
    let head = state.head.unwrap();
    let mut registry = state.registry;
    registry.apply_put(ghost);
    // And a ref on an object that is there but is not a commit (a tree root).
    registry.apply_put(RefEntry { id: ref_id(9), target: head.root, ..registry.get(&ref_id(8)).unwrap().clone() });
    let root = RootState { owner: head.owner, commit: head.commit, root: head.root, registry: registry.encode_checkpoint() };
    let id = next_segment(&fx.store);
    let mut w = SegmentWriter::new(&segs.join(format!("segment-{id:06}.seg")), id).unwrap();
    w.write_entry(&SegmentEntry::RootUpdate(root)).unwrap();
    w.close().unwrap();
    let fs = open_fs(&fx.store);
    let objects = fs.content().stats().objects;
    let e = fs.gc_online(&AtomicBool::new(false)).unwrap_err();
    assert!(e.contains("registry roots") && e.contains(&ref_id(8).to_string()), "{e}");
    assert_eq!(fs.content().stats().objects, objects, "something was deleted");
    close_fs(fs);
    let before = listing(&fx.store.join("packs"));
    let e = gc::gc_report(&fx.store, false).unwrap_err().to_string();
    assert!(e.contains("GC refused") && e.contains(&ref_id(8).to_string()), "{e}");
    assert_eq!(listing(&fx.store.join("packs")), before, "something was deleted");
    // Scrub reports both refs and still checks the other roots (review WR-07).
    let report = scrub::scrub(&fx.store, false).expect("scrub runs and reports the damage");
    assert!(!report.is_clean());
    assert!(report.objects_verified > 100, "the other roots were checked: {}", report.objects_verified);
    let ghost = ObjectKey::example(4242).to_hex();
    let found = |hex: &str| {
        report.errors.iter().any(|e| e.contains(&hex[..16])) || report.damaged.iter().any(|d| d.object.as_deref() == Some(hex))
    };
    assert!(found(&ghost), "the missing commit: {:?} {:?}", report.errors, report.damaged);
    assert!(report.errors.iter().any(|e| e.contains(&ref_id(9).to_string())), "the ref on a tree: {:?}", report.errors);
}

/// CMT-03: GC marks the commits that refs name, not their parents.
#[test]
fn gc_marks_commits_not_parents() {
    let (fx, fs) = build();
    fs.gc_online(&AtomicBool::new(false)).unwrap().expect("not stopped");
    let cs = fs.content();
    let head = fs.meta().head_commit().unwrap();
    assert!(get_value(cs, &head).is_ok(), "the head commit");
    assert!(get_value(cs, &fx.temp_commit).is_ok(), "the commit of the Temp ref");
    assert!(get_value(cs, &fx.unreferenced_parent).is_err(), "the parent of the head, named by no ref");
    assert!(get_value(cs, &fx.seed_commit).is_err(), "the commit of the seed, named by no ref");
}

/// CMT-03: a parent that is gone does not stop a mount, scrub or stats.
#[test]
fn a_pruned_parent_mounts_and_scrubs_clean() {
    let (fx, fs) = build();
    fs.gc_online(&AtomicBool::new(false)).unwrap().expect("not stopped");
    close_fs(fs);
    let cs = content::open_read_only(&fx.store).unwrap();
    assert!(get_value(&cs, &fx.unreferenced_parent).is_err());
    drop(cs);

    let loaded = mount::load_store(&fx.store, WalConfig::PerOp, None);
    assert!(loaded.is_ok(), "mount: {:?}", loaded.err().map(|e| e.to_string()));
    drop(loaded);
    let report = scrub::scrub(&fx.store, false).unwrap();
    assert!(report.is_clean(), "{:?}", report.errors);
    stats::store_stats(&fx.store).unwrap();
}

/// The head check of a mount (CMT-03): a last root record whose commit holds
/// another tree, or whose owner ref names another commit, is refused.
fn refuse_head(change: impl FnOnce(&mut RootState, &Fixture), want: &[&str]) {
    let (fx, fs) = build();
    close_fs(fs);
    let segs = fx.store.join("segments");
    let state = scan_store(&segs).unwrap();
    let head = state.head.unwrap();
    let mut root =
        RootState { owner: head.owner, commit: head.commit, root: head.root, registry: state.registry.encode_checkpoint() };
    change(&mut root, &fx);
    let id = next_segment(&fx.store);
    let mut w = SegmentWriter::new(&segs.join(format!("segment-{id:06}.seg")), id).unwrap();
    w.write_entry(&SegmentEntry::RootUpdate(root)).unwrap();
    w.close().unwrap();

    let err = match mount::load_store(&fx.store, WalConfig::PerOp, None) {
        Ok(_) => panic!("the head check must refuse this store"),
        Err(e) => e.to_string(),
    };
    for w in want {
        assert!(err.contains(w), "{w:?} not in {err}");
    }
}

#[test]
fn mount_refuses_a_head_commit_with_another_tree() {
    refuse_head(
        |root, fx| {
            // The head root stays; the commit becomes the Tag's, whose tree differs.
            let reg = Registry::decode_checkpoint(&root.registry).unwrap();
            root.commit = reg.get(&fx.tag).unwrap().target;
        },
        &["head commit", "holds tree", "names tree"],
    );
}

#[test]
fn mount_refuses_an_owner_ref_that_names_another_commit() {
    refuse_head(
        |root, fx| {
            let mut reg = Registry::decode_checkpoint(&root.registry).unwrap();
            let owner = reg.get(&root.owner).unwrap().clone();
            reg.apply_put(RefEntry { target: fx.temp_commit, ..owner });
            root.registry = reg.encode_checkpoint();
        },
        &["owner ref", "names commit"],
    );
}
