//! Tests of temporary branches (TMP-03 in 34-02): the promote command
//! `root set <store> <temp> kind branch`, its refusals, and the keep of the
//! head that the mount rescue made. The commands run through the real binary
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
use slicefs_cli::mount::{start, StartArgs, Started};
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
