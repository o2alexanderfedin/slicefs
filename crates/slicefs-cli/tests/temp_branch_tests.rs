//! Tests of temporary branches (TMP-03 in 34-02): the promote command
//! `root set <store> <temp> kind branch`, its refusals, and the keep of the
//! head that the mount rescue made. TMP-01 (34-06): `mount --commit <hash>
//! --temp` mounts a commit writable through a new temp ref, and every bad
//! hash or flag mix is refused with no ref record. TMP-01 (34-07): a clean
//! unmount removes the temp ref and reports its final commit; a stop with no
//! shutdown keeps the ref. TMP-02 (34-08): the sweep at a writable mount
//! start gives a temp ref that no mount owns an end time of 24 h, after the
//! replay of its write log. The commands run through the real binary
//! on a store that the library seeds and changes. A mount runs in the test
//! process through `slicefs_cli::mount::start`: nothing is mounted on the
//! host, and there are no sleeps.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, StartArgs, Started, StopReport, TempEnd};
use slicefs_cli::roots::RootLock;
use slicefs_cli::seed::run_seed;
use slicefs_cli::content;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// A seeded store with one small file `a.txt`. Returns the folder that holds
/// it and the store.
fn seeded() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    (dir, store)
}

/// The scan of `store`.
fn scan(store: &Path) -> metadata::segment::StoreState {
    metadata::segment::scan_store(&store.join("segments")).unwrap()
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    scan(store).head.expect("a committed head")
}

/// The entry of the ref `id` in the registry of `store`.
fn entry_of(store: &Path, id: &RefId) -> RefEntry {
    scan(store).registry.get(id).expect("the ref is in the registry").clone()
}

/// The names and sizes of the segment files of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::segment_paths(store)
        .into_iter()
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(&p).unwrap().len()))
        .collect()
}

/// `slicefs <args>` with plain strings.
fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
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

/// The text of stdout of a command that must succeed.
fn stdout_of(out: &Output) -> String {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout.clone()).unwrap()
}

/// The ID that `root create` or `root clone` printed.
fn printed_id(out: &Output) -> RefId {
    RefId::parse(stdout_of(out).trim_end()).expect("a ref ID")
}

/// The clock in Unix seconds.
fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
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

/// Open the store as a mount does (attached to its owner), with a write log
/// per operation.
fn open_fs(store: &Path) -> SliceFsFilesystem {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
    SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()))
}

/// Put `entries` in the registry of `store` the way a mount does, commit and
/// close, so that a command of the binary finds a clean store.
fn plant(store: &Path, entries: Vec<RefEntry>) {
    let fs = open_fs(store);
    for e in entries {
        fs.meta().put_ref(e).unwrap();
    }
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

/// A ref of kind `kind` at the head commit of `store`, with that commit as its
/// parent. `tag` makes the ID distinct; `expires` is the end time (`None`: no
/// end time).
fn ref_at(store: &Path, kind: RefKind, name: &str, tag: u8, expires: Option<u64>) -> RefEntry {
    let commit = head(store).commit;
    let mut props = vec![("name".to_owned(), name.to_owned())];
    if let Some(e) = expires {
        props.push(("expires".to_owned(), e.to_string()));
    }
    RefEntry {
        id: RefId::new_v7(1_700_000_000_000 + u64::from(tag), [tag; 10]),
        kind,
        target: commit,
        created_at: 1_700_000_000 + u64::from(tag),
        parent: Some(commit),
        props: props.into_iter().collect(),
    }
}

/// A temp ref `name` that ends in 24 h, planted in `store`.
fn plant_temp(store: &Path, name: &str, tag: u8) -> RefId {
    let e = ref_at(store, RefKind::Temp, name, tag, Some(now_secs() + 86_400));
    let id = e.id;
    plant(store, vec![e]);
    id
}

/// The ref `id` in `root list --json`.
fn listed(store: &Path, id: &RefId) -> serde_json::Value {
    let out = run(&["--json", "root", "list", store.to_str().unwrap()]);
    let v: serde_json::Value = serde_json::from_slice(&stdout_of(&out).into_bytes()).expect("one JSON object");
    v.get("refs").and_then(|r| r.as_array()).unwrap().iter().find(|r| r["id"] == id.to_string()).cloned().expect("the ref is listed")
}

/// TMP-03: `root set <store> <temp> kind branch` makes the temp ref a branch
/// and removes its end time, with one record. The ID, target, parent, creation
/// time and name stay. No property named `kind` is stored (today the key falls
/// into the free-text arm, which looks like success and changes nothing).
#[test]
fn promote_turns_a_temp_into_a_branch() {
    let (_dir, store) = seeded();
    let t = plant_temp(&store, "t", 1);
    let before = entry_of(&store, &t);
    assert_eq!(before.kind, RefKind::Temp);
    assert!(before.props.contains_key("expires"));
    let head_before = head(&store);

    let out = root("set", &store, &[&t.to_string(), "kind", "branch"]);
    assert_eq!(stdout_of(&out).trim_end(), format!("ref {t}: kind set"));

    let after = entry_of(&store, &t);
    assert_eq!(after.kind, RefKind::Branch, "the kind changed");
    assert!(!after.props.contains_key("expires"), "the end time is gone");
    assert!(!after.props.contains_key("kind"), "no property named kind");
    assert_eq!((after.target, after.parent, after.created_at, after.props.get("name")), (before.target, before.parent, before.created_at, before.props.get("name")));
    let mut expected = before.props.clone();
    expected.remove("expires");
    assert_eq!(after.props, expected, "only the end time left the properties");
    let head_after = head(&store);
    assert_eq!((head_after.owner, head_after.commit), (head_before.owner, head_before.commit), "the head did not change");

    let l = listed(&store, &t);
    assert_eq!(l["kind"], "branch");
    assert!(l["expires_at"].is_null(), "{l}");

    // The JSON of a promote, on a second temp ref.
    let t2 = plant_temp(&store, "t2", 2);
    let out = run(&["--json", "root", "set", store.to_str().unwrap(), &t2.to_string(), "kind", "branch"]);
    let line = stdout_of(&out);
    assert_eq!(line.trim_end().lines().count(), 1, "one JSON line");
    let v: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
    assert_eq!(v, serde_json::json!({"id": t2.to_string(), "key": "kind", "value": "branch"}));
    assert_eq!(entry_of(&store, &t2).kind, RefKind::Branch);
}

/// T-34-06: every other kind change is refused, and a refused command writes
/// nothing: not a value other than `branch`, not a missing value, not a source
/// that is not a temp ref (a branch, a tag, a pin).
#[test]
fn promote_refusals_write_nothing() {
    let (_dir, store) = seeded();
    let t = plant_temp(&store, "t", 1);
    let tag = printed_id(&root("clone", &store, &["main", "--kind", "tag", "--name", "v1"]));
    let pin = printed_id(&run(&["pin", "add", store.to_str().unwrap(), "--ref", "main", "--name", "p1"]));
    let listing = segment_listing(&store);
    let registry = scan(&store).registry.encode_checkpoint();

    let rule = "only a temporary branch can change its kind, and only to branch";
    let t_id = t;
    let t = t.to_string();
    let tag = tag.to_string();
    let pin = pin.to_string();
    let cases: Vec<(Vec<&str>, Vec<String>)> = vec![
        (vec![&t, "kind", "tag"], vec![rule.to_owned(), "kind branch".to_owned()]),
        (vec![&t, "kind", "pin"], vec![rule.to_owned()]),
        (vec![&t, "kind"], vec!["the property kind needs a value".to_owned(), "root set".to_owned(), "kind branch".to_owned()]),
        (vec!["main", "kind", "branch"], vec![rule.to_owned(), "is a branch".to_owned(), "kind branch".to_owned()]),
        (vec![&tag, "kind", "branch"], vec![rule.to_owned(), "is a tag".to_owned(), "kind branch".to_owned()]),
        (vec![&pin, "kind", "branch"], vec![rule.to_owned(), "is a pin".to_owned(), "kind branch".to_owned()]),
    ];
    for (args, texts) in cases {
        let out = root("set", &store, &args);
        let err = failed(&out, 1);
        for text in &texts {
            assert!(err.contains(text.as_str()), "{args:?}: {text:?} not in {err}");
        }
        assert_eq!(segment_listing(&store), listing, "{args:?}: nothing was written");
        assert_eq!(scan(&store).registry.encode_checkpoint(), registry, "{args:?}: the registry is unchanged");
    }
    assert_eq!(entry_of(&store, &t_id).kind, RefKind::Temp, "the temp ref is still a temp ref");
}

/// `kind` is the kind of a ref, not a property: `root unset <ref> kind` is
/// refused with the way to promote, and nothing is written.
#[test]
fn unset_kind_is_refused() {
    let (_dir, store) = seeded();
    let listing = segment_listing(&store);
    let registry = scan(&store).registry.encode_checkpoint();
    let err = failed(&root("unset", &store, &["main", "kind"]), 1);
    assert!(err.contains("kind is the kind of the ref, not a property"), "{err}");
    assert!(err.contains("root set <store> <ref> kind branch"), "{err}");
    assert_eq!(segment_listing(&store), listing, "nothing was written");
    assert_eq!(scan(&store).registry.encode_checkpoint(), registry);
}

/// The WR-02 state: `dev` is a new branch with its own empty commit and the
/// default branch, and `main` is deleted. The head has owner NIL and its
/// commit `C` is the target of no ref. Returns `dev` and `C`.
fn detach_head(store: &Path) -> (RefId, ObjectKey) {
    let dev = printed_id(&root("create", store, &["--name", "dev"]));
    assert!(root("set", store, &["dev", "default"]).status.success());
    let out = root("delete", store, &["main"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let h = head(store);
    assert_eq!(h.owner, RefId::NIL);
    (dev, h.commit)
}

/// A clean unmount: `shutdown`, then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file or its content is gone).
fn file_in(store: &Path, commit: &ObjectKey, name: &str) -> Option<Vec<u8>> {
    let cs = content::open_read_only(store).unwrap();
    let mut io = metadata::store_io::NodeReader(Arc::clone(&cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(&cs))));
    let meta = metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap();
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The temp ref that the rescue made is promoted, survives `gc` and mounts
/// writable with `--root`. This is the whole WR-02 flow: the default branch
/// mounts, the old head is kept as a temp ref, the user keeps it with the
/// command of the note.
#[test]
fn the_rescued_head_can_be_promoted_and_mounted() {
    let (_dir, store) = seeded();
    let (dev, c) = detach_head(&store);

    unmount(start(&store, &StartArgs::default(), None).unwrap());
    let temps: Vec<RefEntry> = scan(&store).registry.iter().filter(|e| e.kind == RefKind::Temp).cloned().collect();
    assert_eq!(temps.len(), 1, "the mount kept the head as one temp ref");
    let r = temps[0].id;
    assert_eq!(temps[0].target, c);

    let out = root("set", &store, &[&r.to_string(), "kind", "branch"]);
    assert_eq!(stdout_of(&out).trim_end(), format!("ref {r}: kind set"));
    let kept = entry_of(&store, &r);
    assert_eq!(kept.kind, RefKind::Branch);
    assert!(!kept.props.contains_key("expires"));

    let out = run(&["gc", store.to_str().unwrap()]);
    assert!(out.status.success(), "gc failed: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(file_in(&store, &c, "a.txt").as_deref(), Some(&b"hello"[..]), "the kept state is not freed");

    let args = StartArgs { root: Some(r.to_string()), ..StartArgs::default() };
    let started = start(&store, &args, None).unwrap();
    assert_eq!(started.fs.meta().owner(), r, "the promoted ref is mounted writable");
    assert_ne!(r, dev);
    unmount(started);
    assert_eq!(entry_of(&store, &r).kind, RefKind::Branch);
}

/// Create `name` in the root directory with `bytes`, through the request
/// handlers (they log each request).
fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// True when the root directory of the mount shows `name`.
fn sees(fs: &SliceFsFilesystem, name: &str) -> bool {
    matches!(handlers::handle_lookup(fs, 1, name), handlers::EntryResult::Ok(..))
}

/// A crash: sync the write log, then stop with no `shutdown`.
fn crash(started: Started) {
    started.fs.meta().flush_wal().unwrap();
    started.stop();
}

/// The start values of a temp mount of the commit `hash`.
fn temp_args(hash: &str) -> StartArgs {
    StartArgs { commit: Some(hash.to_owned()), temp: true, ..StartArgs::default() }
}

/// The error text of a `start` with `args` that must be refused.
fn start_error(store: &Path, args: &StartArgs) -> String {
    match start(store, args, None) {
        Ok(started) => {
            started.stop();
            panic!("start {:?} must be refused", (&args.commit, args.temp, &args.root));
        }
        Err(e) => e.to_string(),
    }
}

/// The refs of kind `temp` in the registry of `store`.
fn temps_of(store: &Path) -> Vec<RefEntry> {
    scan(store).registry.iter().filter(|e| e.kind == RefKind::Temp).cloned().collect()
}

/// TMP-01, tracer: `--commit H --temp` mounts the commit H writable through a
/// new ref of kind `temp`: target and parent H, no end time, not the default.
/// It owns the mount and its lock is held. The mount shows the tree of H (main
/// moved on after H), and a write moves only the temp ref: H and main stay.
#[test]
fn temp_mount_writes_to_a_new_temp_branch() {
    let (_dir, store) = seeded();
    let start_head = head(&store);
    let (main, h) = (start_head.owner, start_head.commit);
    let started = start(&store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "new.txt", b"on main");
    unmount(started);
    let m = entry_of(&store, &main).target;
    assert_ne!(m, h, "main moved on");

    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let registry = started.fs.meta().registry();
    let temps: Vec<RefEntry> = registry.iter().filter(|e| e.kind == RefKind::Temp).cloned().collect();
    assert_eq!(temps.len(), 1, "one temp ref");
    let t = temps[0].clone();
    assert_eq!((t.target, t.parent), (h, Some(h)), "target and parent are the commit");
    assert!(!t.props.contains_key("expires"), "no end time while it is mounted");
    assert_ne!(registry.default_ref(), Some(t.id), "the temp ref is not the default");
    assert_eq!(registry.default_ref(), Some(main));
    assert_eq!(started.fs.meta().owner(), t.id, "the temp ref owns the mount");
    assert!(RootLock::is_held(&store, &t.id), "the mount holds the lock of the temp ref");
    assert!(sees(&started.fs, "a.txt"), "the tree of H");
    assert!(!sees(&started.fs, "new.txt"), "not the tree of main");

    write_file(&started.fs, "t.txt", b"on the temp branch");
    assert!(started.fs.shutdown(), "the final commit must work");
    let registry = started.fs.meta().registry();
    let moved = registry.get(&t.id).expect("the temp ref is still there before stop").target;
    assert_ne!(moved, h, "the commit moved the temp ref");
    assert_eq!(file_in(&store, &moved, "t.txt").as_deref(), Some(&b"on the temp branch"[..]));
    assert_eq!(file_in(&store, &h, "t.txt"), None, "the commit H did not change");
    assert_eq!(registry.get(&main).unwrap().target, m, "main did not move");
    started.stop();
}

/// The switch record comes before the first request of a temp mount: a crash
/// leaves a log that the scan gives to the temp ref.
#[test]
fn a_temp_mount_writes_its_switch_first() {
    let (_dir, store) = seeded();
    let h = head(&store).commit;
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    write_file(&started.fs, "x.txt", b"written on the temp ref");
    crash(started);

    let state = scan(&store);
    assert!(!state.log.is_empty(), "the crash left a log");
    assert_eq!(state.head.unwrap().owner, t, "the log belongs to the temp ref");
    assert_eq!(temps_of(&store).iter().map(|e| e.id).collect::<Vec<_>>(), vec![t]);
}

/// A temp mount of a head that no ref names: the rescue runs first, on the
/// store without the new temp ref, so the head is kept by a temp ref with an
/// end time, and the mount owns a second temp ref with none.
#[test]
fn a_temp_mount_of_a_detached_head_keeps_the_rescue_ref() {
    let (_dir, store) = seeded();
    let (_dev, c) = detach_head(&store);
    let started = start(&store, &temp_args(&c.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    let temps = temps_of(&store);
    assert_eq!(temps.len(), 2, "the rescue ref and the temp ref of the mount");
    let mine = temps.iter().find(|e| e.id == t).expect("the mount owns one of them");
    assert!(!mine.props.contains_key("expires"), "the temp ref of the mount has no end time");
    let rescue = temps.iter().find(|e| e.id != t).unwrap();
    assert!(rescue.props.contains_key("expires"), "the rescue ref has an end time");
    assert_eq!((mine.target, rescue.target), (c, c));
    unmount(started);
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

/// What a refused mount must not change: the registry (as its checkpoint
/// bytes), the head, the number of ref records and the pack files (what a command that writes no object leaves as it was).
fn state_of(store: &Path) -> (Vec<u8>, ObjectKey, usize, Vec<(String, u64)>) {
    let state = scan(store);
    (state.registry.encode_checkpoint(), state.head.unwrap().commit, ref_records(store), common::pack_state(store))
}

/// T-34-15: a hash text that is not 66 hex digits, a key that is not a
/// commit, a key of no object and each bad flag mix are refused, and no ref
/// record is written. The text and flag refusals come before the store is
/// read, so the segment listing stays too. The two that `put_ref` refuses
/// say "not a commit" and name the key; the open before it can leave one new
/// segment, which holds no record.
#[test]
fn temp_refusals_write_nothing() {
    let (_dir, store) = seeded();
    let h = head(&store).commit;
    let tree = {
        let cs = content::open_read_only(&store).unwrap();
        metadata::commit::read_commit(&mut metadata::store_io::NodeReader(Arc::clone(&cs)), &h).unwrap().tree
    };
    let hex = h.to_hex();
    let absent = format!("{}{}", &hex[..65], if hex.ends_with('0') { '1' } else { '0' });
    assert!(ObjectKey::from_hex(&absent).is_some_and(|k| !content::open_read_only(&store).unwrap().contains(&content::to_id(&k))), "the absent key is not in the store");
    let non_hex = format!("{}g{}", &hex[..10], &hex[11..]);

    let listing = segment_listing(&store);
    let state = state_of(&store);

    // Refused before the store is read: the listing does not change either.
    let mut cases: Vec<(StartArgs, &str)> = [&hex[..65], non_hex.as_str(), ""].iter().map(|t| (temp_args(t), "66 hex digits")).collect();
    cases.push((StartArgs { commit: Some(hex.clone()), ..StartArgs::default() }, "--commit needs --temp"));
    cases.push((StartArgs { temp: true, ..StartArgs::default() }, "--temp needs --commit"));
    cases.push((StartArgs { root: Some("main".to_owned()), ..temp_args(&hex) }, "--commit and --root cannot be used together"));
    for (args, want) in cases {
        let err = start_error(&store, &args);
        assert!(err.contains(want), "{:?}: {err}", args.commit);
        assert_eq!(segment_listing(&store), listing, "{:?}", args.commit);
        assert_eq!(state_of(&store), state, "{:?}", args.commit);
        assert!(!store.join("mount.lock").exists(), "{:?}", args.commit);
    }

    // Refused by `put_ref`: the text says "not a commit" and names the key.
    for key in [tree.to_hex(), absent] {
        let err = start_error(&store, &temp_args(&key));
        assert!(err.contains("not a commit") && err.contains(&key), "{key}: {err}");
        assert_eq!(state_of(&store), state, "{key}");
        assert!(temps_of(&store).is_empty(), "{key}: no temp ref");
        assert!(!store.join("mount.lock").exists(), "{key}");
        for p in common::segment_paths(&store).iter().filter(|p| !listing.iter().any(|(n, _)| p.file_name().unwrap().to_string_lossy() == n.as_str())) {
            assert_eq!(metadata::segment::SegmentReader::open(p).unwrap().count(), 0, "{}", p.display());
        }
    }

    // The store is as it was: a good temp mount starts.
    let started = start(&store, &temp_args(&hex), None).unwrap();
    assert_eq!(temps_of(&store).len(), 1);
    unmount(started);
}

/// T-34-24 (coordinator option (b)): a store with no refs has no default
/// branch for a temp mount to return to, so the mount is refused before any
/// write, with the commands that make a branch.
#[test]
fn a_temp_mount_on_a_store_with_no_refs_is_refused() {
    let (_dir, store) = seeded();
    let out = root("delete", &store, &["main", "--force"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let h = head(&store);
    assert_eq!(h.owner, RefId::NIL);
    assert!(scan(&store).registry.is_empty(), "the store has no refs");
    let listing = segment_listing(&store);
    let registry = scan(&store).registry.encode_checkpoint();

    let err = start_error(&store, &temp_args(&h.commit.to_hex()));
    assert!(err.contains("has no refs") && err.contains("slicefs root create"), "{err}");
    assert_eq!(segment_listing(&store), listing, "nothing was written");
    assert_eq!(scan(&store).registry.encode_checkpoint(), registry);
    let after = head(&store);
    assert_eq!((after.owner, after.commit), (h.owner, h.commit), "the head did not change");
    assert!(temps_of(&store).is_empty(), "no temp ref");
    assert!(!store.join("mount.lock").exists());
}

/// A store with refs and no default branch refuses a temp mount with the text
/// of `check_default`, before any write.
#[test]
fn a_temp_mount_needs_a_default_branch() {
    let (_dir, store) = seeded();
    let out = root("unset", &store, &["main", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let h = head(&store).commit;
    let listing = segment_listing(&store);
    let state = state_of(&store);

    let err = start_error(&store, &temp_args(&h.to_hex()));
    assert!(err.contains("no default branch"), "{err}");
    assert_eq!(state_of(&store), state);
    assert_eq!(segment_listing(&store), listing, "nothing was written");
    assert!(temps_of(&store).is_empty(), "no temp ref");
    assert!(!store.join("mount.lock").exists());
}

/// TMP-01, SC3: a clean unmount of a temp mount removes the temp ref in one
/// root record that names the default branch, removes its lock file and
/// reports the final commit. The default branch, the other refs and the
/// commit H do not change. The final commit stays in the store: `pin add`
/// keeps it through `gc`. The next mount opens the default branch and finds no
/// temp ref.
#[test]
fn temp_mount_cleans_up() {
    let (_dir, store) = seeded();
    let start_head = head(&store);
    let (main, h) = (start_head.owner, start_head.commit);
    let started = start(&store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "new.txt", b"on main");
    assert!(started.fs.shutdown(), "the final commit must work");
    assert_eq!(started.stop(), StopReport { temp: None, final_commit_failed: false }, "a mount of a branch reports no temp branch");
    let m = entry_of(&store, &main).target;
    assert_ne!(m, h, "main moved on");
    let _tag = printed_id(&root("clone", &store, &["main", "--kind", "tag", "--name", "v1"]));
    let refs_before: Vec<RefEntry> = scan(&store).registry.iter().cloned().collect();

    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    assert!(RootLock::path(&store, &t).exists(), "the lock file of the temp ref");
    write_file(&started.fs, "t.txt", b"on the temp branch");
    assert!(started.fs.shutdown(), "the final commit must work");
    let report = started.stop();
    let Some(TempEnd::Removed { id, commit: c }) = report.temp else { panic!("the temp ref must be removed: {report:?}") };
    assert_eq!(id, t);
    assert_ne!(c, h, "the final commit holds the write");

    let state = scan(&store);
    let after = state.head.expect("a head");
    assert_eq!((after.owner, after.commit), (main, m), "the head is main at its commit");
    assert!(state.log.is_empty(), "no write log");
    assert!(state.registry.get(&t).is_none(), "the temp ref is gone");
    assert_eq!(state.registry.iter().cloned().collect::<Vec<_>>(), refs_before, "the other refs did not change");
    assert_eq!(state.registry.default_ref(), Some(main));
    assert!(!RootLock::path(&store, &t).exists(), "the lock file of the temp ref is gone");
    assert_eq!(file_in(&store, &c, "t.txt").as_deref(), Some(&b"on the temp branch"[..]));
    assert_eq!(file_in(&store, &h, "t.txt"), None, "the commit H did not change");

    let s = store.to_str().unwrap();
    let out = run(&["pin", "add", s, &c.to_hex(), "--name", "kept"]);
    assert!(out.status.success(), "pin add: {}", String::from_utf8_lossy(&out.stderr));
    let out = run(&["gc", s]);
    assert!(out.status.success(), "gc: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(file_in(&store, &c, "t.txt").as_deref(), Some(&b"on the temp branch"[..]), "the pin keeps the final commit");

    let started = start(&store, &StartArgs::default(), None).unwrap();
    assert_eq!(started.fs.meta().owner(), main, "the next mount opens main");
    assert!(sees(&started.fs, "new.txt") && !sees(&started.fs, "t.txt"), "the tree of main");
    assert!(temps_of(&store).is_empty(), "no temp ref, no rescue ref");
    unmount(started);
}

/// A temp mount with no write: the clean unmount removes the temp ref, and
/// the final commit is the commit that the ref had before the stop.
#[test]
fn a_temp_mount_with_no_write_cleans_up() {
    let (_dir, store) = seeded();
    let main = head(&store).owner;
    let h = head(&store).commit;
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    assert!(started.fs.shutdown(), "the final commit must work");
    let last = started.fs.meta().registry().get(&t).expect("the temp ref before the stop").target;
    let report = started.stop();
    assert_eq!(report.temp, Some(TempEnd::Removed { id: t, commit: last }));
    assert_eq!(last, h, "no write, so no new commit");
    let state = scan(&store);
    assert!(temps_of(&store).is_empty(), "no temp ref");
    assert_eq!(state.head.unwrap().owner, main, "the head is main");
}

/// T-34-18: a stop that did not follow a shutdown is a crash, so the temp
/// ref stays for the crash rule. (a) With a write: the log stays and belongs
/// to the temp ref. (b) With no write: the ref stays too, because a shutdown
/// with a final commit that worked decides, not the scan.
#[test]
fn a_temp_mount_that_did_not_shut_down_keeps_its_ref() {
    // (a) A write, then a crash.
    let (_dir, store) = seeded();
    let h = head(&store).commit;
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    write_file(&started.fs, "x.txt", b"written on the temp ref");
    started.fs.meta().flush_wal().unwrap();
    let report = started.stop();
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t }));
    let state = scan(&store);
    assert_eq!(state.head.unwrap().owner, t, "the temp ref still owns the head");
    assert!(!state.log.is_empty(), "the write log stays");
    assert!(state.registry.get(&t).is_some(), "the temp ref stays");

    // (b) No write, no shutdown.
    let (_dir2, store) = seeded();
    let h = head(&store).commit;
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    let report = started.stop();
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t }));
    let state = scan(&store);
    assert_eq!(state.head.unwrap().owner, t, "the temp ref still owns the head");
    assert!(state.registry.get(&t).is_some(), "the temp ref stays");
}

/// The end time that the sweep must give at a mount start between `t0` and
/// `t1`: 24 h after that start.
fn assert_ttl_from(ends: Option<u64>, t0: u64, t1: u64) {
    let ends = ends.expect("the sweep gave an end time");
    assert!((t0 + 86_400..=t1 + 86_400).contains(&ends), "the end time is the mount start + 24 h: {ends} not in [{t0}, {t1}] + 86400");
}

/// TMP-02, SC4: a crash on a temp mount keeps its temp ref with the writes in
/// the write log and no end time. The next mount of the default branch replays
/// the log onto the temp ref and commits it (its target moves), then the sweep
/// gives it an end time of 24 h after that start. The temp ref has no end time
/// while it is mounted, and main does not change.
#[test]
fn crashed_temp_is_replayed_then_gets_a_ttl() {
    let (_dir, store) = seeded();
    let start_head = head(&store);
    let (main, h) = (start_head.owner, start_head.commit);
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    assert_eq!(started.fs.meta().registry().get(&t).expect("the temp ref").expires_at(), None, "no end time right after the start");
    write_file(&started.fs, "t.txt", b"before the crash");
    started.fs.meta().flush_wal().unwrap();
    assert_eq!(started.stop().temp, Some(TempEnd::Kept { id: t }), "the crash keeps the temp ref");

    let t0 = now_secs();
    let started = start(&store, &StartArgs::default(), None).unwrap();
    let t1 = now_secs();
    assert_eq!(started.fs.meta().owner(), main, "the head owner is main");
    let e = entry_of(&store, &t);
    assert_eq!(e.kind, RefKind::Temp);
    assert_ne!(e.target, h, "the replay committed onto the temp ref");
    assert_eq!(file_in(&store, &e.target, "t.txt").as_deref(), Some(&b"before the crash"[..]));
    assert_ttl_from(e.expires_at(), t0, t1);
    assert_eq!(entry_of(&store, &main).target, h, "main did not move");
    unmount(started);
}

/// TMP-02: the expiry pass removes an ended temp ref at the mount start, but
/// not while a process holds its lock. After the lock goes, the next mount
/// removes it.
#[test]
fn ended_temp_is_reaped_unless_held() {
    let (_dir, store) = seeded();
    let a = ref_at(&store, RefKind::Temp, "a", 1, Some(1));
    let b = ref_at(&store, RefKind::Temp, "b", 2, Some(1));
    let (a, b) = {
        let ids = (a.id, b.id);
        plant(&store, vec![a, b]);
        ids
    };
    let lock = RootLock::try_acquire(&store, &b, false).unwrap().expect("the test holds the lock of B");
    unmount(start(&store, &StartArgs::default(), None).unwrap());
    let registry = scan(&store).registry;
    assert!(registry.get(&a).is_none(), "A ended and is removed");
    assert_eq!(registry.get(&b).map(RefEntry::expires_at), Some(Some(1)), "B is held, so it stays with its end time");
    drop(lock);
    unmount(start(&store, &StartArgs::default(), None).unwrap());
    assert!(scan(&store).registry.get(&b).is_none(), "B is removed when no process holds it");
}

/// Pitfall 4: a temp ref with no owner and no end time (a crash between the
/// `RefPut` of a temp mount and its switch). A tag mount is read-only and does
/// not change it. The next writable mount gives it an end time of 24 h after
/// its start, and changes nothing else in the ref.
#[test]
fn orphan_temp_gets_a_ttl() {
    let (_dir, store) = seeded();
    let o = ref_at(&store, RefKind::Temp, "o", 3, None);
    let id = o.id;
    plant(&store, vec![o]);
    let before = entry_of(&store, &id);
    let _tag = printed_id(&root("clone", &store, &["main", "--kind", "tag", "--name", "v1"]));

    let started = start(&store, &StartArgs { root: Some("v1".to_owned()), ..StartArgs::default() }, None).unwrap();
    assert!(started.fs.is_read_only(), "a tag mounts read-only");
    unmount(started);
    assert_eq!(entry_of(&store, &id), before, "a read-only mount runs no sweep");

    let t0 = now_secs();
    let started = start(&store, &StartArgs::default(), None).unwrap();
    let t1 = now_secs();
    let after = entry_of(&store, &id);
    assert_ttl_from(after.expires_at(), t0, t1);
    let mut want = before.clone();
    want.props.insert("expires".to_owned(), after.expires_at().unwrap().to_string());
    assert_eq!(after, want, "only the end time is new");
    unmount(started);
}

/// The sweep does not change a temp ref whose lock a process holds, nor a
/// temp ref that has an end time. When the lock goes, the next mount gives
/// the first one an end time.
#[test]
fn the_sweep_leaves_held_and_timed_refs() {
    let (_dir, store) = seeded();
    let later = now_secs() + 1000;
    let p = ref_at(&store, RefKind::Temp, "p", 4, None);
    let q = ref_at(&store, RefKind::Temp, "q", 5, Some(later));
    let (p, q) = {
        let ids = (p.id, q.id);
        plant(&store, vec![p, q]);
        ids
    };
    let lock = RootLock::try_acquire(&store, &p, false).unwrap().expect("the test holds the lock of P");
    unmount(start(&store, &StartArgs::default(), None).unwrap());
    assert_eq!(entry_of(&store, &p).expires_at(), None, "a held temp ref gets no end time");
    assert_eq!(entry_of(&store, &q).expires_at(), Some(later), "a temp ref with an end time keeps it");

    drop(lock);
    let t0 = now_secs();
    let started = start(&store, &StartArgs::default(), None).unwrap();
    let t1 = now_secs();
    assert_ttl_from(entry_of(&store, &p).expires_at(), t0, t1);
    assert_eq!(entry_of(&store, &q).expires_at(), Some(later));
    unmount(started);
}

/// Research Q8: the temp ref of a crashed temp mount can be kept as a branch
/// before the next mount. The next mount replays the log onto it, and the
/// sweep does not touch it: it is a branch with no end time and with the write.
#[test]
fn a_crashed_temp_can_be_promoted_before_the_next_mount() {
    let (_dir, store) = seeded();
    let start_head = head(&store);
    let (main, h) = (start_head.owner, start_head.commit);
    let started = start(&store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    write_file(&started.fs, "t.txt", b"before the crash");
    crash(started);

    let out = root("set", &store, &[&t.to_string(), "kind", "branch"]);
    assert_eq!(stdout_of(&out).trim_end(), format!("ref {t}: kind set"));

    let started = start(&store, &StartArgs::default(), None).unwrap();
    assert_eq!(started.fs.meta().owner(), main, "the head owner is main");
    let e = entry_of(&store, &t);
    assert_eq!(e.kind, RefKind::Branch);
    assert!(!e.props.contains_key("expires"), "no end time");
    assert_ne!(e.target, h, "the replay committed onto the branch");
    assert_eq!(file_in(&store, &e.target, "t.txt").as_deref(), Some(&b"before the crash"[..]));
    unmount(started);
}

/// Raise the high-water time of `store` to `t` with an expiry pass at `t`,
/// and commit it. A command with the real clock then has a clock that is
/// behind.
fn raise_high_water(store: &Path, t: u64) {
    let fs = open_fs(store);
    slicefs_cli::expiry::run_pass(fs.meta(), store, t).unwrap();
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    assert!(scan(store).registry.high_water() >= t, "the high-water time is durable");
}

/// An expiry pass at `t`, as a later command with a clock at `t` runs it.
/// Asserts that the pass keeps the ref `id`.
fn assert_a_pass_keeps(store: &Path, t: u64, id: &RefId) {
    let fs = open_fs(store);
    let report = slicefs_cli::expiry::run_pass(fs.meta(), store, t).unwrap();
    assert!(!report.clock_behind, "the clock of this pass is not behind");
    assert!(!report.removed.contains(id), "the pass at {t} removed {id}");
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    assert!(scan(store).registry.get(id).is_some(), "the ref {id} stays");
}

/// CR-01: a writable mount whose clock is behind the high-water time gives no
/// end time to a temp ref that a mount left. An end time from that clock
/// could already be over when the clock is correct again, and the first pass
/// would then remove the ref at once.
#[test]
fn a_clock_behind_gives_no_end_time_to_a_left_temp_ref() {
    let (_dir, store) = seeded();
    let o = ref_at(&store, RefKind::Temp, "o", 6, None);
    let id = o.id;
    plant(&store, vec![o]);
    let later = now_secs() + 3 * 86_400;
    raise_high_water(&store, later);

    unmount(start(&store, &StartArgs::default(), None).unwrap());
    assert_eq!(entry_of(&store, &id).expires_at(), None, "a clock that is behind gives no end time");
    assert_a_pass_keeps(&store, later + 1, &id);
}

/// CR-01 for the WR-02 rescue: a writable mount whose clock is behind the
/// high-water time keeps a head that no ref names as a temp ref with no end
/// time.
#[test]
fn a_clock_behind_gives_the_rescue_ref_no_end_time() {
    let (_dir, store) = seeded();
    let later = now_secs() + 3 * 86_400;
    raise_high_water(&store, later);
    let (_dev, c) = detach_head(&store);

    unmount(start(&store, &StartArgs::default(), None).unwrap());
    let temps = temps_of(&store);
    assert_eq!(temps.len(), 1, "the mount kept the head as one temp ref");
    assert_eq!(temps[0].target, c);
    assert_eq!(temps[0].expires_at(), None, "a clock that is behind gives no end time");
    assert_a_pass_keeps(&store, later + 1, &temps[0].id);
}

/// WR-01: a shutdown whose final commit fails is not a clean unmount. Under
/// `no-wal` the store has no write log, so only the result of the final
/// commit can show that the last writes are not in the head. The temp ref
/// stays and owns the head; no "removed" report gives a stale final commit.
#[test]
fn a_failed_final_commit_keeps_the_temp_ref() {
    let (_dir, store) = seeded();
    let h = head(&store).commit;
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), ..temp_args(&h.to_hex()) };
    let started = start(&store, &args, None).unwrap();
    let t = started.fs.meta().owner();
    write_file(&started.fs, "x.txt", b"not in a commit");
    started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!started.fs.shutdown(), "the final commit must fail");
    let report = started.stop();
    assert_eq!(report.temp, Some(TempEnd::Kept { id: t }), "a failed final commit keeps the temp ref");
    // Owner decision (a): the mount process exits with code 1.
    assert!(report.final_commit_failed, "the report says that the final commit failed");
    assert_eq!(report.result().unwrap_err().to_string(), FINAL_COMMIT_FAILED);
    let state = scan(&store);
    assert_eq!(state.head.unwrap().owner, t, "the temp ref still owns the head");
    assert!(state.registry.get(&t).is_some(), "the temp ref stays");
}

/// The error of a mount whose final commit failed (exit code 1).
const FINAL_COMMIT_FAILED: &str = "the final commit at the unmount failed; the head does not hold the last writes of the mount; the next mount replays a write log that the mount left";

/// Owner decision (a): a failed final commit of a mount of a branch (not a
/// temp mount) also fails the mount process. A clean unmount and a stop
/// with no shutdown (a crash) report no failed final commit.
#[test]
fn a_failed_final_commit_fails_the_mount() {
    let (_dir, store) = seeded();
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), ..StartArgs::default() };
    let started = start(&store, &args, None).unwrap();
    write_file(&started.fs, "x.txt", b"not in a commit");
    started.fs.meta().test_fail_next_commit_at(metadata::store::CommitFault::AfterApply);
    assert!(!started.fs.shutdown(), "the final commit must fail");
    let report = started.stop();
    assert_eq!(report, StopReport { temp: None, final_commit_failed: true });
    assert_eq!(report.result().unwrap_err().to_string(), FINAL_COMMIT_FAILED);

    let started = start(&store, &StartArgs::default(), None).unwrap();
    assert!(started.fs.shutdown(), "the final commit must work");
    let report = started.stop();
    assert!(!report.final_commit_failed && report.result().is_ok(), "{report:?}");

    // A stop with no shutdown is a crash, not a failed final commit.
    let report = start(&store, &StartArgs::default(), None).unwrap().stop();
    assert!(!report.final_commit_failed && report.result().is_ok(), "{report:?}");
}

/// `slicefs root <sub> <store> <extra...>` against a store that a mount of
/// this process holds: stdout and stderr go to files under `dir`, and the
/// client runs with a 30 s deadline. Returns the exit code, stdout and
/// stderr.
fn online_root(dir: &Path, tag: &str, sub: &str, store: &Path, extra: &[&str]) -> (Option<i32>, String, String) {
    let out = dir.join(format!("{tag}.out"));
    let err = dir.join(format!("{tag}.err"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["root", sub, store.to_str().unwrap()])
        .args(extra)
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .expect("run slicefs");
    let t = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if t.elapsed() > std::time::Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the client ran for more than 30 s; stderr: {}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    (status.code(), std::fs::read_to_string(&out).unwrap(), std::fs::read_to_string(&err).unwrap())
}

/// A temp mount of the head commit of `store` with the file `p.txt`, and
/// its temp ref made a branch through the mount (`root set <temp> kind
/// branch`). Returns the mount, the ref, `main` and the commit of the start.
fn promoted_temp_mount(dir: &Path, store: &Path) -> (Started, RefId, RefId, ObjectKey) {
    let start_head = head(store);
    let (main, h) = (start_head.owner, start_head.commit);
    let started = start(store, &temp_args(&h.to_hex()), None).unwrap();
    let t = started.fs.meta().owner();
    write_file(&started.fs, "p.txt", b"on the promoted branch");
    let (code, stdout, stderr) = online_root(dir, "promote", "set", store, &[&t.to_string(), "kind", "branch"]);
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, format!("ref {t}: kind set\n"));
    let e = started.fs.meta().registry().get(&t).cloned().unwrap();
    assert_eq!((e.kind, e.expires_at()), (RefKind::Branch, None), "the mount made the temp ref a branch");
    (started, t, main, h)
}

/// CONTEXT [Research F13], Pitfall 9: a temp ref that `root set <temp> kind
/// branch` made a branch while mounted stays at the clean unmount: the stop
/// reports `Promoted` with the final commit, no switch record moves the
/// head, the ref keeps its lock file, and `main` does not move.
#[test]
fn promoted_while_mounted_stays() {
    let (dir, store) = seeded();
    let (started, t, main, h) = promoted_temp_mount(dir.path(), &store);
    assert!(started.fs.shutdown(), "the final commit must work");
    let report = started.stop();
    let Some(TempEnd::Promoted { id, commit }) = report.temp else { panic!("the promoted ref must stay: {report:?}") };
    assert_eq!(id, t);
    let state = scan(&store);
    let e = state.registry.get(&t).cloned().expect("the promoted ref stays");
    assert_eq!((e.kind, e.expires_at(), e.target), (RefKind::Branch, None, commit));
    let tip = state.head.expect("a head");
    assert_eq!((tip.owner, tip.commit), (t, commit), "the head stays with the promoted ref");
    assert!(state.log.is_empty(), "no write log");
    assert_eq!(file_in(&store, &commit, "p.txt").as_deref(), Some(&b"on the promoted branch"[..]));
    assert_eq!(entry_of(&store, &main).target, h, "main did not move");
    assert!(RootLock::path(&store, &t).exists(), "the lock file of the ref stays");
}

/// F13: the same promote, then a stop with no shutdown (a crash). The stop
/// reports `Promoted` with the last commit of the ref and prints no kept
/// note. The next mount of `main` replays the write log onto the ref, and
/// the sweep gives it no end time: it is a branch.
#[test]
fn promoted_then_crash_stays() {
    let (dir, store) = seeded();
    let (started, t, main, h) = promoted_temp_mount(dir.path(), &store);
    started.fs.meta().flush_wal().unwrap();
    assert_eq!(started.stop().temp, Some(TempEnd::Promoted { id: t, commit: h }), "the crash keeps the promoted ref");

    let started = start(&store, &StartArgs::default(), None).unwrap();
    assert_eq!(started.fs.meta().owner(), main, "the next mount opens main");
    let e = entry_of(&store, &t);
    assert_eq!((e.kind, e.expires_at()), (RefKind::Branch, None), "a branch with no end time");
    assert_ne!(e.target, h, "the replay committed onto the ref");
    assert_eq!(file_in(&store, &e.target, "p.txt").as_deref(), Some(&b"on the promoted branch"[..]));
    unmount(started);
    assert_eq!(entry_of(&store, &t).kind, RefKind::Branch);
}
