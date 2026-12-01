//! Binary tests of `slicefs pin` (PIN-01), and (in later plans) of the expiry
//! pass and the per-root lock. They run the real binary on a store that the
//! library seeds and changes. No FUSE mount and no sleeps.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::registry::{Registry, RefId};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::seed::run_seed;
use slicefs_cli::content;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// Pseudo random bytes that depend on `seed`.
fn data(seed: u64, n: usize) -> Vec<u8> {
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

/// A seeded store with the file `a.bin` (300 KiB, distinct bytes) in its
/// tree. Returns the folder that holds it, the store and the bytes of `a.bin`.
fn seeded() -> (TempDir, PathBuf, Vec<u8>) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(7, 300 << 10);
    std::fs::write(src.join("a.bin"), &bytes).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    (dir, store, bytes)
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    metadata::segment::scan_store(&store.join("segments")).unwrap().head.expect("a committed head")
}

/// The registry of the committed state of `store`.
fn registry_of(store: &Path) -> Registry {
    metadata::segment::scan_store(&store.join("segments")).unwrap().registry
}

/// `slicefs <args>` with plain strings.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs pin <sub> <store> <extra...>`.
fn pin(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let store = store.to_str().unwrap();
    let mut args = vec!["pin", sub, store];
    args.extend_from_slice(extra);
    run(&args)
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let store = store.to_str().unwrap();
    let mut args = vec!["root", sub, store];
    args.extend_from_slice(extra);
    run(&args)
}

/// The text of stderr, with a check that the command exited with `code`.
fn failed(out: &Output, code: i32) -> String {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(code), "stdout: {} stderr: {err}", String::from_utf8_lossy(&out.stdout));
    err
}

/// The ID that a successful `pin add` or `root create` printed.
fn printed_id(out: &Output) -> RefId {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    RefId::parse(String::from_utf8(out.stdout.clone()).unwrap().trim_end()).expect("a ref ID")
}

/// `pin add <store> --ref main --name <name>`: the ID of the pin.
fn pin_main(store: &Path, name: &str) -> RefId {
    printed_id(&pin("add", store, &["--ref", "main", "--name", name]))
}

/// `slicefs --json <args>` as a value; the command must succeed.
fn json_of(args: &[&str]) -> serde_json::Value {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let out = run(&all);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("one JSON object")
}

/// `slicefs --json pin list <store>`.
fn pin_list_json(store: &Path) -> serde_json::Value {
    json_of(&["pin", "list", store.to_str().unwrap()])
}

/// The number of the next segment of `store`.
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

/// Commit, then close the write log and the chunk store.
fn close_fs(fs: SliceFsFilesystem) {
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

/// Write a new file in the root directory.
fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, bytes).unwrap();
    fs.test_release(ino, fh).unwrap();
}

/// The owner branch moves on: `a.bin` goes, `b.bin` comes. Returns the bytes
/// of `b.bin`.
fn move_on(store: &Path) -> Vec<u8> {
    let b_bytes = data(8, 300 << 10);
    let fs = open_fs(store);
    fs.simulate_unlink(1, "a.bin").unwrap();
    write_file(&fs, "b.bin", &b_bytes);
    close_fs(fs);
    b_bytes
}

/// The tree of the commit `commit`, as a read-only metadata store.
fn tree_of(cs: &Arc<chunk_store::ChunkStore>, store: &Path, commit: &ObjectKey) -> metadata::store::DictMetadataStore {
    let mut io = metadata::store_io::NodeReader(Arc::clone(cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(cs))));
    metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap()
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file or its content is gone).
fn file_in(store: &Path, commit: &ObjectKey, name: &str) -> Option<Vec<u8>> {
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The objects of the file `name` in the tree of the commit `commit`.
fn objects_of(store: &Path, commit: &ObjectKey, name: &str) -> Vec<chunk_store::ObjectId> {
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).unwrap();
    let manifest = meta.get_manifest(ino).unwrap();
    chunk_store::file::file_objects(&cs, content::to_id(&manifest[0])).unwrap()
}

/// PIN-01, success criterion 4: a pin keeps its commit, and so the files of
/// its tree, through a GC after the owner branch moved on.
#[test]
fn a_pin_keeps_its_commit_through_gc() {
    let (_dir, store, a_bytes) = seeded();
    let old = head(&store).commit;
    let out = pin("add", &store, &["--ref", "main", "--name", "keep"]);
    let id = printed_id(&out);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(text.trim_end().len(), 36, "{text:?}");
    assert_eq!(text.trim_end().as_bytes()[14], b'7', "a UUIDv7: {text:?}");
    let entry = registry_of(&store).get(&id).cloned().expect("the pin is in the registry");
    assert_eq!((entry.kind, entry.target, entry.parent), (metadata::registry::RefKind::Pin, old, None));

    let b_bytes = move_on(&store);
    let new = head(&store).commit;
    assert_ne!(new, old);
    assert!(file_in(&store, &new, "a.bin").is_none(), "main no longer has a.bin");

    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let target = registry_of(&store).get(&id).unwrap().target;
    assert_eq!(target, old);
    assert!(file_in(&store, &target, "a.bin").as_deref() == Some(a_bytes.as_slice()), "a.bin of the pin is damaged");
    assert!(file_in(&store, &new, "b.bin").as_deref() == Some(b_bytes.as_slice()), "b.bin of main is damaged");
}

/// `pin list` shows pins only, in the shape of `root list`.
#[test]
fn pin_list_shows_pins_only() {
    let (_dir, store, _) = seeded();
    let id = pin_main(&store, "keep");

    let v = pin_list_json(&store);
    assert_eq!(v["schema"], 1);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 1, "{v}");
    let r = &refs[0];
    assert_eq!((r["id"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["name"].as_str().unwrap()), (id.to_string().as_str(), "pin", "keep"));
    assert!(r["expires_at"].is_null(), "{r}");
    assert!(r["parent"].is_null(), "a pin has no parent: {r}");
    assert_eq!(r["target"], head(&store).commit.to_hex());
    assert_eq!(r["default"], false);

    // The same rows as `root list --kind pin`.
    let all = json_of(&["root", "list", store.to_str().unwrap()]);
    let kinds: Vec<&str> = all["refs"].as_array().unwrap().iter().map(|r| r["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds.len(), 2, "{all}");
    assert!(kinds.contains(&"branch") && kinds.contains(&"pin"), "{kinds:?}");
    assert_eq!(json_of(&["root", "list", store.to_str().unwrap(), "--kind", "pin"]), v);

    let out = pin("list", &store, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "a header and one pin: {text}");
    assert!(lines[0].starts_with("ID") && lines[1].contains("pin") && lines[1].contains("keep"), "{text}");
    assert!(!text.contains("main"), "{text}");
}

/// PIN-01, MNT-02: `pin rm` removes the pin; the next GC frees what only the
/// pin kept. It prints the commit of the pin and removes the lock file.
#[test]
fn pin_rm_then_gc_frees_the_pinned_data() {
    let (_dir, store, a_bytes) = seeded();
    let old = head(&store).commit;
    let id = pin_main(&store, "keep");
    move_on(&store);
    let a_objects = objects_of(&store, &old, "a.bin");
    assert!(a_objects.len() > 10, "{}", a_objects.len());

    // GC with the pin: every object of a.bin stays.
    assert!(run(&["gc", store.to_str().unwrap()]).status.success());
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(a_objects.iter().all(|o| cs.read(o).is_ok()), "an object of a.bin is gone while the pin holds it");
    }
    assert!(file_in(&store, &old, "a.bin").as_deref() == Some(a_bytes.as_slice()));

    let out = pin("rm", &store, &["keep"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim_end(), format!("removed pin {id}; commit {}", old.to_hex()));
    assert!(registry_of(&store).get(&id).is_none());
    assert!(!slicefs_cli::roots::RootLock::path(&store, &id).exists(), "the lock file is removed");
    // `pin rm` frees nothing itself.
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(a_objects.iter().all(|o| cs.read(o).is_ok()), "pin rm freed an object");
    }

    assert!(run(&["gc", store.to_str().unwrap()]).status.success());
    let cs = content::open_read_only(&store).unwrap();
    assert!(a_objects.iter().all(|o| cs.read(o).is_err()), "an object of a.bin is still in the store");
}

/// T-33-27: `pin rm` takes pins only. A branch that is not the default (the
/// store refuses to delete the owner and the default by itself, so `main`
/// would not test the kind filter), a tag and a temp ref are refused and
/// stay; `root delete` removes a pin.
#[test]
fn pin_rm_takes_pins_only() {
    let (_dir, store, _) = seeded();
    let dev = printed_id(&root("create", &store, &["--name", "dev"]));
    let tag = printed_id(&root("clone", &store, &["main", "--name", "t1", "--kind", "tag"]));
    let id = pin_main(&store, "keep");
    let before = registry_of(&store).len();

    for (sel, kind) in [("dev", "branch"), ("main", "branch"), ("t1", "tag")] {
        let err = failed(&pin("rm", &store, &[sel]), 1);
        assert!(err.contains(&format!("is a {kind}")), "{sel}: {err}");
    }
    assert_eq!(registry_of(&store).len(), before, "a refusal writes nothing");
    assert!(registry_of(&store).get(&dev).is_some() && registry_of(&store).get(&tag).is_some());

    // The ID of a branch is refused the same way.
    let err = failed(&pin("rm", &store, &[&dev.to_string()]), 1);
    assert!(err.contains("is a branch"), "{err}");
    assert!(registry_of(&store).get(&dev).is_some());

    // `root delete` removes a pin of any selector.
    let out = root("delete", &store, &[&id.to_string()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(registry_of(&store).get(&id).is_none());
    // And `pin rm` of an absent pin names the selector.
    let err = failed(&pin("rm", &store, &["keep"]), 1);
    assert!(err.contains("no ref matches \"keep\""), "{err}");
}

/// A pin is a clone source: the clone is a branch at the commit of the pin.
#[test]
fn a_pin_is_a_clone_source() {
    let (_dir, store, a_bytes) = seeded();
    let old = head(&store).commit;
    let id = pin_main(&store, "keep");
    move_on(&store);

    let out = root("clone", &store, &["keep", "--name", "from-pin"]);
    let clone = printed_id(&out);
    let entry = registry_of(&store).get(&clone).cloned().unwrap();
    assert_eq!((entry.kind, entry.target, entry.parent), (metadata::registry::RefKind::Branch, old, Some(old)));
    assert!(registry_of(&store).get(&id).is_some(), "the pin stays");
    assert!(file_in(&store, &old, "a.bin").as_deref() == Some(a_bytes.as_slice()));
}
