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

/// MNT-02: a pin whose root lock a process holds is refused by `pin rm`, and
/// nothing is written (the lock file of a held ref stays). After the holder
/// lets go, the removal works.
#[test]
fn pin_rm_refuses_a_held_pin() {
    let (_dir, store, _) = seeded();
    let id = pin_main(&store, "keep");
    let listing = segment_listing(&store);
    let checkpoint = registry_of(&store).encode_checkpoint();
    let held = slicefs_cli::roots::RootLock::try_acquire(&store, &id, false).unwrap().expect("the lock is free");
    let err = failed(&pin("rm", &store, &["keep"]), 1);
    assert!(err.contains(&format!("ref {id} is mounted; unmount it first")), "{err}");
    assert_eq!(segment_listing(&store), listing);
    assert_eq!(registry_of(&store).encode_checkpoint(), checkpoint);
    assert!(slicefs_cli::roots::RootLock::path(&store, &id).exists(), "the lock file of a held ref stays");

    drop(held);
    let out = pin("rm", &store, &["keep"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(registry_of(&store).get(&id).is_none());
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

// ── pin add by hash, --ttl (33-08 task 2) ─────────────────────────────────────

/// The names and sizes of the segment files of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::segment_paths(store)
        .into_iter()
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(&p).unwrap().len()))
        .collect()
}

/// The number of ref records (`RefPut` and `RefDel`) in all segments of `store`.
fn ref_records(store: &Path) -> usize {
    use metadata::segment::SegmentEntry;
    common::segment_paths(store)
        .iter()
        .flat_map(|p| metadata::segment::SegmentReader::open(p).unwrap())
        .filter(|e| matches!(e, SegmentEntry::RefPut(_) | SegmentEntry::RefDel(_)))
        .count()
}

/// What a refused command must not change: the registry (as its checkpoint
/// bytes), the head, the number of ref records and the number of objects.
fn state_of(store: &Path) -> (Vec<u8>, ObjectKey, usize, u64) {
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    (state.registry.encode_checkpoint(), state.head.unwrap().commit, ref_records(store), content::open_read_only(store).unwrap().stats().objects)
}

/// PIN-01: a full commit hash (66 hex digits) makes a pin, in lower or upper
/// case. The commit is named by no ref at that time (the owner branch moved
/// on, and no GC ran), so the first add is the raw-hash path of protocol C:
/// the closure is verified. The pin then keeps the old files through a GC.
#[test]
fn pin_add_takes_a_full_commit_hash() {
    let (_dir, store, a_bytes) = seeded();
    let old = head(&store).commit;
    move_on(&store);
    assert!(registry_of(&store).iter().all(|e| e.target != old), "no ref names the old commit");

    let hex = old.to_hex();
    assert_eq!(hex.len(), 66);
    let first = printed_id(&pin("add", &store, &[&hex, "--name", "by-hash"]));
    let upper = printed_id(&pin("add", &store, &[&hex.to_uppercase(), "--name", "by-upper"]));
    assert_ne!(first, upper);

    let v = pin_list_json(&store);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 2, "{v}");
    for r in refs {
        assert_eq!((r["kind"].as_str().unwrap(), r["target"].as_str().unwrap()), ("pin", hex.as_str()), "{r}");
    }

    // The JSON of the add holds the id, the full target and the end time (none here).
    let j = json_of(&["pin", "add", store.to_str().unwrap(), &hex]);
    assert_eq!(j["target"], hex);
    assert!(j["expires_at"].is_null(), "{j}");
    assert_eq!(j["id"].as_str().unwrap().len(), 36);

    assert!(run(&["gc", store.to_str().unwrap()]).status.success());
    assert!(file_in(&store, &old, "a.bin").as_deref() == Some(a_bytes.as_slice()), "a.bin of the pinned hash is damaged");
}

/// T-33-25: a hash that is not 66 hex digits, a key that is not a commit and
/// a key that is not in the store are refused with exit 1 and no record.
/// The first two are refused before the store is opened, so the segment
/// listing is the same too. The two that `put_ref` refuses hold the text
/// "not a commit" and the name of the pin.
#[test]
fn pin_add_refuses_bad_targets_and_writes_nothing() {
    let (_dir, store, _) = seeded();
    let old = head(&store).commit;
    let tree = {
        let cs = content::open_read_only(&store).unwrap();
        metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &old).unwrap().tree
    };
    let hex = old.to_hex();
    let absent = format!("{}{}", &hex[..65], if hex.ends_with('0') { '1' } else { '0' });
    assert!(ObjectKey::from_hex(&absent).is_some_and(|k| !content::open_read_only(&store).unwrap().contains(&content::to_id(&k))), "the absent key is not in the store");
    let non_hex = format!("{}g{}", &hex[..10], &hex[11..]);

    let listing = segment_listing(&store);
    let state = state_of(&store);

    // Refused in `decide`: the listing does not change either.
    for (text, want) in [(&hex[..65], "66 hex digits"), (non_hex.as_str(), "66 hex digits"), ("", "66 hex digits"), (&hex[..64], "66 hex digits")] {
        let err = failed(&pin("add", &store, &[text, "--name", "p"]), 1);
        assert!(err.contains(want) && err.contains("--ref"), "{text:?}: {err}");
        assert_eq!(segment_listing(&store), listing, "{text:?}");
        assert_eq!(state_of(&store), state, "{text:?}");
    }

    // Refused by `put_ref`: the text names the pin and says "not a commit".
    for (key, name) in [(tree.to_hex(), "tree-pin"), (absent, "absent-pin")] {
        let err = failed(&pin("add", &store, &[&key, "--name", name]), 1);
        assert!(err.contains("not a commit") && err.contains(&format!("({name})")) && err.contains(&key), "{key}: {err}");
        assert_eq!(state_of(&store), state, "{key}");
        // `open_offline` made a segment before `put_ref` refused: it holds no record.
        for p in common::segment_paths(&store).iter().filter(|p| !listing.iter().any(|(n, _)| p.file_name().unwrap().to_string_lossy() == n.as_str())) {
            assert_eq!(metadata::segment::SegmentReader::open(p).unwrap().count(), 0, "{}", p.display());
        }
    }

    // The store is as it was: it lists, and a good add works.
    assert_eq!(registry_of(&store).len(), 1);
    printed_id(&pin("add", &store, &[&hex, "--name", "ok"]));
    assert_eq!(registry_of(&store).len(), 2);
}

/// T-33-26: `--ttl` is stored as the absolute end time `now + ttl` in Unix
/// seconds, in the property `expires` as decimal text. A bad TTL is refused
/// with exit 1 and writes nothing; 3650 days is the most.
#[test]
fn pin_ttl_is_an_absolute_expiry() {
    let (_dir, store, _) = seeded();
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let t0 = now();
    let id = printed_id(&pin("add", &store, &["--ref", "main", "--name", "week", "--ttl", "7d"]));
    let t1 = now();

    let v = pin_list_json(&store);
    let r = &v["refs"].as_array().unwrap()[0];
    let (created, expires) = (r["created_at"].as_u64().unwrap(), r["expires_at"].as_u64().unwrap());
    assert_eq!(expires - created, 604_800, "{r}");
    assert!((t0..=t1).contains(&created), "created_at {created} is the clock of the command ({t0}..{t1})");
    assert!(expires >= t0 + 604_800 && expires <= t1 + 604_800, "an absolute time, not a duration: {expires}");
    assert_eq!(r["props"]["expires"], expires.to_string(), "the property is decimal text: {r}");
    assert_eq!(registry_of(&store).get(&id).unwrap().props.get("expires").unwrap(), &expires.to_string());
    // The text list shows the end time as a UTC time.
    let text = String::from_utf8(pin("list", &store, &[]).stdout).unwrap();
    assert!(text.lines().nth(1).unwrap().contains('T') && text.contains("EXPIRES"), "{text}");

    // The JSON of the add has the same end time.
    let j = json_of(&["pin", "add", store.to_str().unwrap(), "--ref", "main", "--ttl", "90s"]);
    let (id2, ends) = (j["id"].as_str().unwrap().to_owned(), j["expires_at"].as_u64().unwrap());
    let entry = registry_of(&store).get(&RefId::parse(&id2).unwrap()).cloned().unwrap();
    assert_eq!((entry.expires_at(), entry.created_at + 90), (Some(ends), ends));

    // Each unit.
    for (ttl, secs) in [("30s", 30), ("30m", 1_800), ("24h", 86_400), ("2w", 1_209_600), ("3650d", 315_360_000)] {
        let id = printed_id(&pin("add", &store, &["--ref", "main", "--ttl", ttl]));
        let e = registry_of(&store).get(&id).cloned().unwrap();
        assert_eq!(e.expires_at(), Some(e.created_at + secs), "--ttl {ttl}");
    }

    // Bad TTLs write nothing.
    let listing = segment_listing(&store);
    let state = state_of(&store);
    for (ttl, want) in [
        ("0s", "more than zero"),
        ("5x", "unit"),
        ("3651d", "at most 3650 days"),
        ("7", "needs a unit"),
        ("", "empty"),
        ("d", "digits only"),
        ("+5s", "digits only"),
        ("7D", "lower-case"),
    ] {
        let err = failed(&pin("add", &store, &["--ref", "main", "--ttl", ttl]), 1);
        assert!(err.contains("the TTL") && err.contains(want), "--ttl {ttl:?}: {err}");
        assert_eq!(segment_listing(&store), listing, "--ttl {ttl:?}");
        assert_eq!(state_of(&store), state, "--ttl {ttl:?}");
    }
    // A value that starts with `-` is refused by the option parser (exit 2).
    failed(&pin("add", &store, &["--ref", "main", "--ttl", "-5s"]), 2);
    assert_eq!(segment_listing(&store), listing);
    assert_eq!(state_of(&store), state);
}

/// REG-04: a pin name follows the name rules; a refused name writes nothing.
#[test]
fn pin_names_follow_reg04() {
    let (_dir, store, _) = seeded();
    let listing = segment_listing(&store);
    let state = state_of(&store);
    let uuid = RefId::new_v7(1_700_000_000_000, [1; 10]).to_string();
    for (name, rule) in [("-x", "start with '-'"), ("", "empty"), ("a\u{7}", "control character"), (uuid.as_str(), "look like a ref ID")] {
        let err = failed(&pin("add", &store, &["--ref", "main", "--name", name]), 1);
        assert!(err.contains("is refused") && err.contains(rule), "name {name:?}: {err}");
        assert_eq!(segment_listing(&store), listing, "name {name:?}");
        assert_eq!(state_of(&store), state, "name {name:?}");
    }
    // An ID prefix and a bad `--ref` also write nothing.
    let err = failed(&pin("add", &store, &["--ref", "nosuchref"]), 1);
    assert!(err.contains("no ref matches \"nosuchref\""), "{err}");
    let err = failed(&pin("add", &store, &["--ref", "abc"]), 1);
    assert!(err.contains("too short"), "{err}");
    assert_eq!(segment_listing(&store), listing);
    assert_eq!(state_of(&store), state);
}

// ── The expiry pass (PIN-02) ─────────────────────────────────────────────────
//
// `now` is injected: no test sleeps. Every commit raises the high-water time
// of the registry to the real clock, so an injected time is `base + offset`
// with `base` the real Unix seconds at the start of the test.

use metadata::registry::{RefEntry, RefKind};
use slicefs_cli::expiry::{run_pass, Skip};
use slicefs_cli::roots::RootLock;

const DAY: u64 = 86_400;

/// The real Unix seconds now.
fn base() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// A ref at the head commit of `store`. `tag` makes the ID distinct.
fn ref_at(store: &Path, kind: RefKind, name: &str, tag: u8, created_at: u64, props: &[(&str, &str)]) -> RefEntry {
    let mut all: Vec<(String, String)> = vec![("name".to_owned(), name.to_owned())];
    all.extend(props.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())));
    RefEntry {
        id: RefId::new_v7(created_at.max(1) * 1000, [tag; 10]),
        kind,
        target: head(store).commit,
        created_at,
        parent: None,
        props: all.into_iter().collect(),
    }
}

/// Put `entries` in the registry of `store` the way a mount does, commit and
/// close, so that a command of the binary finds a clean store.
fn plant(store: &Path, entries: Vec<RefEntry>) {
    let fs = open_fs(store);
    for e in entries {
        fs.meta().put_ref(e).unwrap();
    }
    close_fs(fs);
}

/// Close the write log and the chunk store with no commit: what a crash
/// leaves is what the scan of the segments shows.
fn close_without_commit(fs: SliceFsFilesystem) {
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

/// PIN-02: the pass removes each ended ref of any kind with its own synced
/// record, and keeps a ref that has not ended.
#[test]
fn expiry_removes_ended_refs_with_one_record_each() {
    let (_dir, store, _) = seeded();
    let base = base();
    let e = base + 100;
    let p1 = ref_at(&store, RefKind::Pin, "p1", 1, base, &[("expires", &e.to_string())]);
    let t1 = ref_at(&store, RefKind::Temp, "t1", 2, base, &[("expires", &e.to_string())]);
    let p2 = ref_at(&store, RefKind::Pin, "p2", 3, base, &[("expires", &(base + 100_000).to_string())]);
    // An end time equal to `now` has ended; one second later has not.
    let p3 = ref_at(&store, RefKind::Pin, "p3", 4, base, &[("expires", &(base + 1000).to_string())]);
    let p4 = ref_at(&store, RefKind::Pin, "p4", 5, base, &[("expires", &(base + 1001).to_string())]);
    let (p1_id, t1_id, p2_id, p3_id, p4_id) = (p1.id, t1.id, p2.id, p3.id, p4.id);
    plant(&store, vec![p1, t1, p2, p3, p4]);

    let fs = open_fs(&store);
    let epoch = fs.meta().registry_epoch();
    let report = run_pass(fs.meta(), &store, base + 1000).unwrap();
    assert!(!report.clock_behind);
    let mut removed = report.removed.clone();
    removed.sort();
    let mut want = vec![p1_id, t1_id, p3_id];
    want.sort();
    assert_eq!(removed, want);
    assert!(report.skipped.is_empty(), "{:?}", report.skipped);
    assert_eq!(fs.meta().registry_epoch(), epoch + 3, "one record for each removal");
    // The removal records are durable with no commit.
    close_without_commit(fs);
    let reg = registry_of(&store);
    assert!(reg.get(&p1_id).is_none() && reg.get(&t1_id).is_none() && reg.get(&p3_id).is_none(), "ended refs are gone");
    assert!(reg.get(&p2_id).is_some() && reg.get(&p4_id).is_some(), "a pin that has not ended stays");
    // The lock files of the removed refs are gone too.
    assert!(!RootLock::path(&store, &p1_id).exists() && !RootLock::path(&store, &t1_id).exists());
}

/// T-33-29: while `now` is behind the highest time that the registry has seen,
/// the pass removes nothing and says so; at that time it works.
#[test]
fn expiry_waits_while_the_clock_is_behind() {
    let (_dir, store, _) = seeded();
    let base = base();
    let future = base + 100 * DAY;
    let tag = ref_at(&store, RefKind::Tag, "later", 1, future, &[]);
    let pin = ref_at(&store, RefKind::Pin, "ended", 2, base, &[("expires", &(base + 10).to_string())]);
    let pin_id = pin.id;
    plant(&store, vec![tag, pin]);

    let fs = open_fs(&store);
    assert_eq!(fs.meta().high_water(), future, "the tag raised the high-water time");
    let epoch = fs.meta().registry_epoch();
    let report = run_pass(fs.meta(), &store, base + 50 * DAY).unwrap();
    assert!(report.clock_behind);
    assert!(report.removed.is_empty() && report.skipped.is_empty());
    assert_eq!(fs.meta().registry_epoch(), epoch, "nothing was written");
    assert!(fs.meta().registry().get(&pin_id).is_some());

    // At the high-water time itself the clock is not behind.
    let report = run_pass(fs.meta(), &store, fs.meta().high_water()).unwrap();
    assert!(!report.clock_behind);
    assert_eq!(report.removed, vec![pin_id]);
    close_without_commit(fs);
}

/// T-33-37: a held ref, the owner and the default branch are never removed,
/// also when they have ended.
#[test]
fn expiry_skips_held_owner_and_default_refs() {
    let (_dir, store, _) = seeded();
    let base = base();
    let main = registry_of(&store).iter().find(|e| e.props.get("name").map(String::as_str) == Some("main")).cloned().unwrap();
    // The owner (and default) branch has an end time in the past.
    let mut owner = main.clone();
    owner.props.insert("expires".to_owned(), "1".to_owned());
    let pin = ref_at(&store, RefKind::Pin, "held", 1, base, &[("expires", "1")]);
    let pin_id = pin.id;
    plant(&store, vec![owner, pin]);

    let lock = RootLock::try_acquire(&store, &pin_id, false).unwrap().expect("the lock is free");
    let fs = open_fs(&store);
    let report = run_pass(fs.meta(), &store, base + 1000).unwrap();
    assert!(report.removed.is_empty(), "{:?}", report.removed);
    let mut skipped = report.skipped.clone();
    skipped.sort_by_key(|(id, _)| *id);
    let mut want = vec![(main.id, Skip::Owner), (pin_id, Skip::Held)];
    want.sort_by_key(|(id, _)| *id);
    assert_eq!(skipped, want);
    assert!(fs.meta().registry().get(&pin_id).is_some() && fs.meta().registry().get(&main.id).is_some());
    close_fs(fs);

    // A branch that is the default but not the owner, with an end time in the past.
    let dev = ref_at(&store, RefKind::Branch, "dev", 2, base, &[("expires", "1"), ("default", "1")]);
    let dev_id = dev.id;
    plant(&store, vec![dev]);
    let fs = open_fs(&store);
    assert_eq!(fs.meta().registry().default_ref(), Some(dev_id));
    let report = run_pass(fs.meta(), &store, base + 1000).unwrap();
    assert!(report.removed.is_empty(), "{:?}", report.removed);
    assert!(report.skipped.contains(&(dev_id, Skip::Default)), "{:?}", report.skipped);
    assert!(report.skipped.contains(&(main.id, Skip::Owner)), "{:?}", report.skipped);
    assert!(report.skipped.contains(&(pin_id, Skip::Held)), "{:?}", report.skipped);
    close_fs(fs);

    // After the holder lets go, the next pass removes the pin.
    drop(lock);
    let fs = open_fs(&store);
    let report = run_pass(fs.meta(), &store, base + 1000).unwrap();
    assert_eq!(report.removed, vec![pin_id]);
    assert!(fs.meta().registry().get(&pin_id).is_none());
    close_fs(fs);
}

/// The time that a pass notes is in the checkpoint of the next commit.
#[test]
fn the_pass_time_survives_a_commit_and_a_reload() {
    let (_dir, store, _) = seeded();
    let base = base();
    let fs = open_fs(&store);
    assert!(fs.meta().high_water() < base + 5000);
    run_pass(fs.meta(), &store, base + 5000).unwrap();
    close_fs(fs);
    assert!(registry_of(&store).high_water() >= base + 5000, "{}", registry_of(&store).high_water());
}

// ── The pass in the commands ─────────────────────────────────────────────────

/// The IDs in the JSON of `root list`.
fn listed_ids(store: &Path) -> Vec<String> {
    json_of(&["root", "list", store.to_str().unwrap()])["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

/// PIN-02: a changing command removes an ended pin first.
#[test]
fn a_mutating_command_removes_an_ended_pin_first() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);

    let out = root("create", &store, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(&format!("removed expired ref {id}")), "{err}");
    assert_eq!(pin_list_json(&store)["refs"].as_array().unwrap().len(), 0, "the ended pin is gone");
    assert!(registry_of(&store).get(&id).is_none());
    assert!(!RootLock::path(&store, &id).exists(), "its lock file is gone");
    // The new branch is there: the command still did its own work.
    assert_eq!(listed_ids(&store).len(), 2, "main and the new branch");
}

/// T-33-29: while the clock is behind the newest time of the store, a
/// changing command works but removes nothing and says why.
#[test]
fn a_mutating_command_skips_expiry_while_the_clock_is_behind() {
    let (_dir, store, _) = seeded();
    let base = base();
    let tag = ref_at(&store, RefKind::Tag, "later", 1, base + 100 * DAY, &[]);
    let ended = ref_at(&store, RefKind::Pin, "old", 2, base, &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![tag, ended]);

    let out = root("create", &store, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("note: expiry skipped: the clock (") && err.contains(") is behind the newest time this store has seen ("), "{err}");
    assert!(!err.contains("removed expired"), "{err}");
    let listed = pin_list_json(&store);
    assert_eq!(listed["refs"].as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed["refs"][0]["id"], id.to_string());
    assert!(registry_of(&store).high_water() >= base + 100 * DAY, "the high-water time did not go down");
}

/// The pass runs before the command decides: a command on a ref that has just
/// ended sees that it is gone.
#[test]
fn a_command_on_a_ref_that_just_expired_sees_it_gone() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);

    let err = failed(&root("clone", &store, &[&id.to_string(), "--name", "x"]), 1);
    assert!(err.contains("no ref matches"), "{err}");
    assert!(err.contains(&format!("removed expired ref {id}")), "{err}");
    // The removal is kept although the command failed.
    assert!(!listed_ids(&store).contains(&id.to_string()));
    assert!(registry_of(&store).get(&id).is_none());
    // No clone was made.
    assert_eq!(listed_ids(&store).len(), 1);
}

/// T-33-31: a reader shows an ended pin and removes nothing.
#[test]
fn readers_never_expire() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);
    let listing = segment_listing(&store);
    let state = state_of(&store);

    let out = pin("list", &store, &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("old"), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("expired"));
    assert_eq!(pin_list_json(&store)["refs"][0]["id"], id.to_string());
    let out = root("list", &store, &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("old"));
    assert!(listed_ids(&store).contains(&id.to_string()));
    let log = root("log", &store, &["main"]);
    assert!(log.status.success(), "{}", String::from_utf8_lossy(&log.stderr));

    assert_eq!(segment_listing(&store), listing, "no segment was made or removed");
    assert_eq!(state_of(&store), state);
    assert!(registry_of(&store).get(&id).is_some());
}

// ── The mount and its root lock (MNT-02) ─────────────────────────────────────

use slicefs_cli::mount::{start, StartArgs};

/// The ID of the default branch (the owner of a seeded store).
fn main_id(store: &Path) -> RefId {
    registry_of(store).default_ref().expect("a default branch")
}

/// The `mounted` flag that `root list --json` shows for `id`.
fn mounted_flag(store: &Path, id: &RefId) -> bool {
    let listed = json_of(&["root", "list", store.to_str().unwrap()]);
    let row = listed["refs"].as_array().unwrap().iter().find(|r| r["id"] == id.to_string()).expect("the ref is listed").clone();
    row["mounted"].as_bool().expect("a mounted flag")
}

/// MNT-02, success criterion 5: a writable mount holds the lock of its ref
/// while it runs, and `root list` of another process shows it.
#[test]
fn a_mount_holds_the_root_lock_of_its_ref() {
    let (_dir, store, _) = seeded();
    let main = main_id(&store);
    assert!(!mounted_flag(&store, &main), "not mounted before the mount");
    let started = start(&store, &StartArgs::default(), None).expect("the mount starts");
    assert!(mounted_flag(&store, &main), "the mount holds the lock of main");
    started.stop();
    assert!(!mounted_flag(&store, &main), "stop released the lock");
}

/// T-33-30: a lock that another process holds refuses the mount, and the mount
/// leaves nothing behind.
#[test]
fn a_held_root_lock_refuses_the_mount() {
    let (_dir, store, _) = seeded();
    let main = main_id(&store);
    let held = RootLock::try_acquire(&store, &main, false).unwrap().expect("the lock is free");
    let err = start(&store, &StartArgs::default(), None).err().expect("the mount is refused").to_string();
    assert!(err.contains("mounted"), "{err}");
    assert!(!store.join("mount.lock").exists(), "the refused mount left mount.lock");
    drop(held);
    // The store lock of the refused mount is free again: a mount works now.
    let started = start(&store, &StartArgs::default(), None).expect("the mount starts after the drop");
    started.stop();
}

/// PIN-02: mount start removes an ended ref, after the replay.
#[test]
fn mount_start_removes_ended_refs() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let live = ref_at(&store, RefKind::Pin, "live", 2, base(), &[("expires", &(base() + 100_000).to_string())]);
    let (ended_id, live_id) = (ended.id, live.id);
    plant(&store, vec![ended, live]);
    let started = start(&store, &StartArgs::default(), None).expect("the mount starts");
    {
        let reg = started.fs.meta().registry();
        assert!(reg.get(&ended_id).is_none(), "the mount removed the ended pin");
        assert!(reg.get(&live_id).is_some(), "a pin that has not ended stays");
    }
    started.stop();
    let reg = registry_of(&store);
    assert!(reg.get(&ended_id).is_none(), "the removal is durable");
    assert!(reg.get(&live_id).is_some());
    assert!(!RootLock::path(&store, &ended_id).exists(), "the lock file of the removed ref is gone");
}

// ── Offline gc and the pass (PIN-02) ─────────────────────────────────────────

/// T-33-33: offline `gc` removes an ended pin before it takes its roots, so
/// the data that only the pin held is freed in the same run.
#[test]
fn offline_gc_runs_the_expiry_pass_first() {
    let (_dir, store, _) = seeded();
    let old = head(&store).commit;
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);
    move_on(&store);
    let a_objects = objects_of(&store, &old, "a.bin");
    assert!(a_objects.len() > 10, "{}", a_objects.len());
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(a_objects.iter().all(|o| cs.read(o).is_ok()), "the pin holds a.bin before the gc");
    }

    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("removed expired ref {id}")), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(registry_of(&store).get(&id).is_none(), "the ended pin is gone");
    let cs = content::open_read_only(&store).unwrap();
    assert!(a_objects.iter().all(|o| cs.read(o).is_err()), "an object of a.bin is still in the store");
}

/// WR-03: the expiry pass of offline `gc` fails (here `roots` is a file, so
/// the lock of the ended pin cannot be made; a full disk fails the same way).
/// The GC does not stop: it prints a note and frees the garbage with the
/// refs that the store has. The pin stays, and the next `gc` removes it.
#[test]
fn offline_gc_goes_on_when_the_expiry_pass_fails() {
    let (_dir, store, _) = seeded();
    let old = head(&store).commit;
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);
    move_on(&store);
    // The second move makes `b.bin` garbage: no ref holds the commit that has it.
    let mid = head(&store).commit;
    let b_objects = objects_of(&store, &mid, "b.bin");
    let fs = open_fs(&store);
    fs.simulate_unlink(1, "b.bin").unwrap();
    write_file(&fs, "c.bin", &data(9, 300 << 10));
    close_fs(fs);
    let a_objects = objects_of(&store, &old, "a.bin");

    let roots = store.join("roots");
    if roots.is_dir() {
        std::fs::remove_dir_all(&roots).unwrap();
    }
    std::fs::write(&roots, b"not a folder").unwrap();
    let out = run(&["gc", store.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(err.contains("note: expiry skipped: "), "{err}");
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("GC"), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(registry_of(&store).get(&id).is_some(), "the pin stays");
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(b_objects.iter().all(|o| cs.read(o).is_err()), "the GC did not free b.bin");
        assert!(a_objects.iter().all(|o| cs.read(o).is_ok()), "the pin holds a.bin");
    }

    std::fs::remove_file(&roots).unwrap();
    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("removed expired ref {id}")), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(registry_of(&store).get(&id).is_none());
    let cs = content::open_read_only(&store).unwrap();
    assert!(a_objects.iter().all(|o| cs.read(o).is_err()), "an object of a.bin is still in the store");
}

/// With no ended ref, offline `gc` opens nothing for the pass: no segment is
/// made or removed, and the pins stay.
#[test]
fn offline_gc_with_nothing_ended_writes_no_segment() {
    let (_dir, store, _) = seeded();
    let base = base();
    let live = ref_at(&store, RefKind::Pin, "live", 1, base, &[("expires", &(base + 100_000).to_string())]);
    let forever = ref_at(&store, RefKind::Pin, "forever", 2, base, &[]);
    // The default branch with an end time in the past is never removed, so it does not need a pass either.
    let main = registry_of(&store).iter().find(|e| e.props.get("name").map(String::as_str) == Some("main")).cloned().unwrap();
    let mut owner = main.clone();
    owner.props.insert("expires".to_owned(), "1".to_owned());
    let (live_id, forever_id) = (live.id, forever.id);
    plant(&store, vec![live, forever, owner]);
    let listing = segment_listing(&store);
    let state = state_of(&store);

    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("expired"), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(segment_listing(&store), listing, "gc made or changed a segment");
    assert_eq!(state_of(&store), state);
    let reg = registry_of(&store);
    assert!(reg.get(&live_id).is_some() && reg.get(&forever_id).is_some() && reg.get(&main.id).is_some());
}

/// A store with a write log that no mount replayed: offline `gc` does not run
/// the pass (it would commit nothing and leave records beside the log). The
/// pin stays and says why; the next mount replays the log, then removes it.
#[test]
fn offline_gc_skips_the_pass_while_a_write_log_is_pending() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);
    leave_a_crash_log(&store);
    let listing = segment_listing(&store);

    let out = run(&["gc", store.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(err.contains("expiry") && err.contains("write log"), "{err}");
    assert!(registry_of(&store).get(&id).is_some(), "the pass did not run");
    assert_eq!(segment_listing(&store), listing, "gc made or changed a segment");

    let started = start(&store, &StartArgs::default(), None).expect("the mount starts");
    assert!(started.fs.meta().registry().get(&id).is_none(), "the mount removed it after the replay");
    started.stop();
    assert!(registry_of(&store).get(&id).is_none());
}

// ── A bad stored `expires` value (review IN-05) ──────────────────────────────

/// A bad `expires` value in a stored record never stops the store from
/// loading. `put_ref` refuses such a value, so the test writes the record by
/// hand. The ref never ends, the pass names it on stderr, `root list` shows
/// the value, a commit keeps it, and `root unset <ref> expires` repairs it.
#[test]
fn a_bad_stored_expires_value_never_stops_the_store() {
    let (_dir, store, _) = seeded();
    let pin = ref_at(&store, RefKind::Pin, "bad", 1, base(), &[]);
    let id = pin.id;
    put_with_bad_expires(&store, pin);

    let reg = registry_of(&store);
    let stored = reg.get(&id).expect("the store loads, with the pin");
    assert_eq!(stored.props.get("expires").map(String::as_str), Some("10000000x0"));
    assert_eq!(stored.expires_at(), None, "a bad value is no end time");

    // A reader lists it and shows the value.
    let out = root("list", &store, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let row = text.lines().find(|l| l.contains(" bad ")).unwrap_or_else(|| panic!("{text}"));
    assert!(row.ends_with("expires=10000000x0"), "{row}");
    assert!(pin_list_json(&store)["refs"][0]["expires_at"].is_null());

    // A changing command works, keeps the pin and names the bad value.
    let out = root("create", &store, &[]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(err.contains(&format!("note: ref {id} (bad) has a bad expires value")), "{err}");
    assert!(err.contains("root unset"), "{err}");
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert!(state.log.is_empty());
    assert!(state.registry.get(&id).is_some(), "the commit kept the pin in its checkpoint");
    assert_eq!(state.registry.len(), 3);

    // gc and a mount start load it too.
    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let started = start(&store, &StartArgs::default(), None).expect("the mount starts");
    assert!(started.fs.meta().registry().get(&id).is_some());
    started.stop();

    // A write that keeps the bad value is refused; the unset repairs the ref.
    let err = failed(&root("set", &store, &[&id.to_string(), "note", "v"]), 1);
    assert!(err.contains("expires"), "{err}");
    let out = root("unset", &store, &[&id.to_string(), "expires"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let reg = registry_of(&store);
    assert!(!reg.get(&id).unwrap().props.contains_key("expires"));

    // The delete of a default branch with a bad value is refused before it
    // writes: the step that clears `default` would be refused.
    let main = reg.iter().find(|e| e.props.get("name").map(String::as_str) == Some("main")).cloned().unwrap();
    put_with_bad_expires(&store, main.clone());
    let listing = segment_listing(&store);
    let err = failed(&root("delete", &store, &["main", "--force"]), 1);
    assert!(err.contains(&format!("ref {}: the change is refused", main.id)) && err.contains("expires"), "{err}");
    assert_eq!(segment_listing(&store), listing, "a refusal writes nothing");
    assert_eq!(head(&store).owner, main.id, "the head is still attached to main");
}

/// Append a `RefPut` of `entry` with the `expires` value `10000000x0` in a new
/// segment, as a damaged or hand-made record would. `put_ref` refuses such a
/// value, so the bytes are made by hand: a good value, then one digit made a
/// letter.
fn put_with_bad_expires(store: &Path, mut entry: RefEntry) {
    use metadata::segment::{SegmentEntry, SegmentWriter};
    entry.props.insert("expires".to_owned(), "1000000000".to_owned());
    let mut bytes = entry.encode();
    let at = bytes.windows(10).position(|w| w == b"1000000000").unwrap();
    bytes[at + 8] = b'x';
    let n = next_segment(store);
    let mut w = SegmentWriter::new(&store.join("segments").join(format!("segment-{n:06}.seg")), n).unwrap();
    w.write_entry(&SegmentEntry::RefPut(bytes)).unwrap();
    w.sync().unwrap();
    w.close().unwrap();
}

/// A crash: the file `late.txt` was written, the write log has it, no commit
/// followed.
fn leave_a_crash_log(store: &Path) {
    use slicefs_cli::handlers;
    let fs = open_fs(store);
    // Through the handlers, which log each request (the `test_*` calls do not).
    let (ino, fh) = match handlers::handle_create(&fs, 1, "late.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create late.txt"),
    };
    assert!(matches!(handlers::handle_write(&fs, fh, 0, b"not committed"), handlers::WriteResult::Ok(_)));
    assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok));
    fs.meta().flush_wal().unwrap();
    std::mem::forget(fs); // a crash: no commit, no destroy
    assert!(!metadata::segment::scan_store(&store.join("segments")).unwrap().log.is_empty(), "the log is pending");
}

// ── Test gaps of the review (IN-11 a, b) ─────────────────────────────────────

/// IN-11 (b): a root command on a store with a pending write log runs the
/// pass. The removal is a synced record beside the log: nothing is
/// committed, no old segment goes, and the removal stays through the replay
/// and the commit of the next mount.
#[test]
fn a_command_removes_an_ended_pin_beside_a_pending_log() {
    let (_dir, store, _) = seeded();
    let ended = ref_at(&store, RefKind::Pin, "old", 1, base(), &[("expires", "1")]);
    let id = ended.id;
    plant(&store, vec![ended]);
    leave_a_crash_log(&store);
    let old = common::segment_paths(&store);

    let out = root("create", &store, &["--name", "new"]);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{err}");
    assert!(err.contains(&format!("removed expired ref {id}")), "{err}");
    let new_id = printed_id(&out);
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert!(state.registry.get(&id).is_none(), "the pin is gone in the scan");
    assert!(state.registry.get(&new_id).is_some());
    assert!(!state.log.is_empty(), "the log is still there: no commit");
    for p in &old {
        assert!(p.exists(), "{} was deleted by an offline command", p.display());
    }

    let started = start(&store, &StartArgs::default(), None).expect("the mount starts");
    assert!(common::dump(&started.fs).contains_key("/late.txt"), "the write was lost");
    assert!(started.fs.meta().registry().get(&id).is_none(), "the removal was lost in the replay");
    started.stop();
    let reg = registry_of(&store);
    assert!(reg.get(&id).is_none() && reg.get(&new_id).is_some(), "the commit of the mount kept the removal and the branch");
}

/// IN-11 (a): protocol C offline. A GC that roots only the head and reads the
/// commit object of an old state keeps that object and frees the rest of the
/// state. `pin add <old hash>` then finds a commit that is not whole: exit 1,
/// the text "is not whole in the store", and no change.
#[test]
fn pin_add_refuses_a_commit_that_is_not_whole() {
    use std::sync::atomic::AtomicBool;
    let (_dir, store, _) = seeded();
    let old = head(&store).commit;
    move_on(&store);
    let a_objects = objects_of(&store, &old, "a.bin");
    {
        let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
        let mut io = content::store_io(&store).unwrap();
        let cs = Arc::clone(io.store());
        let boundary = cs.gc_begin_full().unwrap();
        let roots = state.gc_roots(&mut io).unwrap();
        for o in chunk_store::file::file_objects(&cs, content::to_id(&old)).unwrap() {
            cs.read(&o).unwrap();
        }
        let live = metadata::gc::live_objects_exact(&cs, &roots.meta_roots, &roots.file_roots, &AtomicBool::new(false)).unwrap().unwrap();
        cs.gc_finish_full(live, boundary).unwrap();
        drop(io);
        cs.close().unwrap();
    }
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &old).is_ok(), "the commit object is there");
        assert!(a_objects.iter().any(|o| !cs.contains(o)), "an object of a.bin was freed");
    }
    let state = state_of(&store);

    let hex = old.to_hex();
    let err = failed(&pin("add", &store, &[&hex, "--name", "late"]), 1);
    assert!(err.contains("is not whole in the store") && err.contains("(late)") && err.contains(&hex), "{err}");
    assert_eq!(state_of(&store), state, "a refusal changes nothing");
}
