//! Registry checks that stay with the old GC off (GC-01, CMT-03): a registry
//! that did not load stops every reader, scrub reports a ref whose commit is
//! gone, and a mount refuses a head commit that does not match its ref.
//! No FUSE mount.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind, Registry};
use metadata::segment::{scan_store, RootState, SegmentEntry, SegmentWriter};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::{content, gc, mount, scrub, seed, stats};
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

struct Fixture {
    _dir: TempDir,
    store: PathBuf,
    tag: RefId,
    /// The commit of the Temp ref.
    temp_commit: ObjectKey,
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

    let fs = open_fs(&store);
    let (tag, pin, temp) = (ref_id(1), ref_id(2), ref_id(3));

    write_file(&fs, "tag.bin", &data(1, 300 << 10));
    fs.meta().commit_head().unwrap();
    put_at_head(&fs, tag, RefKind::Tag, "v1");

    fs.simulate_unlink(1, "tag.bin").unwrap();
    write_file(&fs, "pin.bin", &data(2, 300 << 10));
    fs.meta().commit_head().unwrap();
    put_at_head(&fs, pin, RefKind::Pin, "pin");

    fs.simulate_unlink(1, "pin.bin").unwrap();
    write_file(&fs, "temp.bin", &data(3, 300 << 10));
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

    (Fixture { _dir: dir, store, tag, temp_commit }, fs)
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
    assert!(gc::gc_report(&fx.store).is_err(), "gc");
    assert!(scrub::scrub(&fx.store, false).is_err(), "scrub");
    assert!(stats::store_stats(&fx.store).is_err(), "stats");
    assert_eq!(listing(&fx.store.join("packs")), packs, "packs/ is unchanged");
    assert_eq!(listing(&fx.store.join("segments")), segs, "segments/ is unchanged");
}

#[test]
fn scrub_reports_a_ref_whose_commit_is_gone() {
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
