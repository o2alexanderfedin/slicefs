//! Binary tests of `slicefs root` (ROOT-02, MNT-02). They run the real
//! binary on a store that the library seeds and changes. No FUSE mount.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::registry::{RefEntry, RefId, RefKind};
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::roots::RootLock;
use slicefs_cli::seed::run_seed;
use slicefs_cli::{content, header};
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// A seeded store with one small file. Returns the folder that holds it,
/// the store and the ID of its branch (the owner of the head).
fn seeded() -> (TempDir, PathBuf, RefId) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = head(&store).owner;
    (dir, store, main)
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    metadata::segment::scan_store(&store.join("segments")).unwrap().head.expect("a committed head")
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs --json root list <store>` as a value; the command must succeed.
fn list_json(store: &Path) -> serde_json::Value {
    let out = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "root list failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("root list --json prints one JSON object")
}

/// ROOT-02, tracer: the seeded store lists its default branch, in JSON with
/// full IDs and hashes, and in text with the short prefix.
#[test]
fn list_shows_the_seeded_branch() {
    let (_dir, store, main) = seeded();
    let commit = head(&store).commit;

    let v = list_json(&store);
    assert_eq!(v["schema"], 1);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 1, "{v}");
    let r = &refs[0];
    assert_eq!(r["id"], main.to_string());
    assert_eq!(r["id"].as_str().unwrap().len(), 36);
    assert_eq!(r["kind"], "branch");
    assert_eq!(r["name"], "main");
    assert_eq!(r["default"], true);
    assert_eq!(r["mounted"], false);
    assert!(r["parent"].is_null(), "{r}");
    assert!(r["expires_at"].is_null(), "{r}");
    assert_eq!(r["target"], commit.to_hex());
    assert_eq!(r["target"].as_str().unwrap().len(), 66);
    let short = r["id_short"].as_str().unwrap();
    assert!(short.len() >= 6 && main.hex().starts_with(short), "{short}");

    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains(short) && text.contains("main") && text.contains("default"), "{text}");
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

/// Put one ref per `(n, kind, name)` at the head of `store`, as a mount does
/// (attached to its branch, a write log per operation), then commit and
/// close. The IDs come from one millisecond, so they share a long prefix.
/// The library does not check names.
fn plant(store: &Path, refs: &[(u8, RefKind, &str)]) -> Vec<RefId> {
    let refs: Vec<_> = refs.iter().map(|&(n, kind, name)| (n, kind, name, Vec::new())).collect();
    plant_props(store, &refs)
}

/// A ref to plant: byte for the ID, kind, name, more properties.
type PlantedRef<'a> = (u8, RefKind, &'a str, Vec<(&'a str, &'a str)>);

/// Like `plant`, with more properties on each ref.
fn plant_props(store: &Path, refs: &[PlantedRef]) -> Vec<RefId> {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    let mut ids = Vec::new();
    for (n, kind, name, extra) in refs {
        let (n, kind) = (*n, *kind);
        let id = RefId::new_v7(1_700_000_000_000, [n; 10]);
        let entry = RefEntry {
            id,
            kind,
            target: fs.meta().head_commit().unwrap(),
            created_at: 1_700_000_000,
            parent: None,
            props: std::iter::once(("name", *name)).chain(extra.iter().copied()).map(|(k, v)| (k.to_owned(), v.to_owned())).collect(),
        };
        fs.meta().put_ref(entry).unwrap();
        ids.push(id);
    }
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    ids
}

/// The `mounted` value of the ref `id` in `root list --json`.
fn mounted(store: &Path, id: &RefId) -> bool {
    let v = list_json(store);
    let r = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == id.to_string()).expect("the ref is listed");
    r["mounted"].as_bool().unwrap()
}

/// MNT-02, D11: only a held `roots/<id>.lock` says mounted. A list makes no
/// lock file or folder; a lock file that nobody holds and a crash marker of
/// the store say not mounted.
#[test]
fn mounted_comes_from_the_root_flock_only() {
    let (_dir, store, main) = seeded();

    assert!(!mounted(&store, &main));
    assert!(!store.join("roots").exists(), "a list must not make roots/");

    let lock = RootLock::try_acquire(&store, &main, false).unwrap().expect("a free lock");
    assert!(mounted(&store, &main), "a lock held by another process is mounted");
    drop(lock);
    assert!(!mounted(&store, &main), "released");

    // The file is still there, with no holder.
    assert!(RootLock::path(&store, &main).exists());
    assert!(!mounted(&store, &main), "a lock file with no holder is not mounted");

    // A crash marker of the store (a bare `mount.lock`) is never consulted.
    std::fs::remove_file(RootLock::path(&store, &main)).unwrap();
    std::fs::write(store.join("mount.lock"), b"12345").unwrap();
    assert!(!mounted(&store, &main), "a bare mount.lock is not mounted");
    assert!(!RootLock::path(&store, &main).exists(), "a list must not make the lock file");
}

/// ROOT-02, offline scope: `root list` takes no store lock, so it runs
/// while a mount (or `gc`, `seed`, `rehash`) holds the store.
#[test]
fn list_runs_while_the_store_is_in_use() {
    let (_dir, store, main) = seeded();
    let _held = header::lock_offline(&store).unwrap();
    assert!(header::lock_offline(&store).is_err(), "the store is held");
    let v = list_json(&store);
    assert_eq!(v["refs"][0]["id"], main.to_string());
}

/// ROOT-02 / D16: `--kind` filters; the prefix is the shortest one that is
/// unique over all refs, also when the filter hides the others.
#[test]
fn list_filters_by_kind_and_shows_unique_prefixes() {
    let (_dir, store, main) = seeded();
    let ids = plant(&store, &[(1, RefKind::Tag, "t1"), (2, RefKind::Tag, "t2"), (3, RefKind::Tag, "t3"), (4, RefKind::Pin, "p1")]);

    let names = |kind: &str| -> Vec<String> {
        let out = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str(), "--kind".as_ref(), kind.as_ref()]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let mut n: Vec<String> = v["refs"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_owned()).collect();
        n.sort();
        n
    };
    assert_eq!(names("tag"), ["t1", "t2", "t3"]);
    assert_eq!(names("pin"), ["p1"]);
    assert_eq!(names("branch"), ["main"]);
    assert!(names("temp").is_empty());

    let v = list_json(&store);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 5, "{v}");
    let all: Vec<(String, String)> =
        refs.iter().map(|r| (r["id"].as_str().unwrap().replace('-', ""), r["id_short"].as_str().unwrap().to_owned())).collect();
    for (i, (full, short)) in all.iter().enumerate() {
        assert!(short.len() >= 6, "{short}");
        assert!(full.starts_with(short.as_str()), "{short} is not a prefix of {full}");
        for (j, (other, _)) in all.iter().enumerate() {
            assert!(i == j || !other.starts_with(short.as_str()), "{short} is not unique: {other}");
        }
    }
    // The four planted IDs share their first 13 digits, so their prefixes
    // are long; and a prefix under `--kind` is the one of the full list.
    let planted: Vec<&String> = ids.iter().map(|id| &all.iter().find(|(f, _)| *f == id.hex()).unwrap().1).collect();
    assert!(planted.iter().all(|s| s.len() > 12), "{planted:?}");
    let only_pin = slicefs(&["--json".as_ref(), "root".as_ref(), "list".as_ref(), store.as_os_str(), "--kind".as_ref(), "pin".as_ref()]);
    let pin: serde_json::Value = serde_json::from_slice(&only_pin.stdout).unwrap();
    assert_eq!(pin["refs"][0]["id_short"], planted[3].as_str());
    assert!(main.hex().starts_with(&all.iter().find(|(f, _)| *f == main.hex()).unwrap().1));
}

/// T-33-04: a control character in a name never reaches the terminal in
/// text output; the JSON holds the exact string.
#[test]
fn list_escapes_control_chars_in_text() {
    let (_dir, store, _main) = seeded();
    let name = "a\u{1b}[2Jb";
    plant(&store, &[(1, RefKind::Tag, name)]);

    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!out.stdout.contains(&0x1b), "an ESC byte reached the output");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("a\\u{1b}[2Jb"), "{text}");

    let v = list_json(&store);
    assert!(v["refs"].as_array().unwrap().iter().any(|r| r["name"] == name), "{v}");
}

/// ROOT-02: the reserved properties `default` and `expires` have their own
/// columns (FLAGS, EXPIRES), so the PROPS column must not repeat them. `name`
/// is the NAME column. Other properties show as `key=value`.
#[test]
fn list_text_props_column_leaves_out_the_reserved_properties() {
    let (_dir, store, main) = seeded();
    // The seeded default branch: `default` is in FLAGS, nothing is left for PROPS.
    let v = list_json(&store);
    assert!(v["refs"][0]["props"].get("default").is_some(), "the seeded branch holds the reserved property: {v}");
    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let mut lines = text.lines();
    let header = lines.next().unwrap();
    assert_eq!(header.split_whitespace().rev().take(2).collect::<Vec<_>>(), ["PROPS", "FLAGS"], "{header}");
    let row = lines.next().unwrap();
    assert!(row.starts_with(&main.hex()[..6]) && lines.next().is_none(), "{text}");
    assert_eq!(row.split_whitespace().last(), Some("-"), "PROPS is empty: {row}");
    assert_eq!(row.split_whitespace().rev().take(2).collect::<Vec<_>>(), ["-", "default"], "default in FLAGS, - in PROPS: {row}");
    assert!(!text.contains("default="), "{text}");

    // A ref with `expires` and one free property: EXPIRES shows the time,
    // PROPS shows only the free property.
    plant_props(&store, &[(5, RefKind::Pin, "p5", vec![("expires", "1800000000"), ("k", "v")])]);
    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let row = text.lines().find(|l| l.contains("p5")).unwrap();
    assert!(row.contains("2027-01-15T08:00:00Z"), "EXPIRES column: {row}");
    assert_eq!(row.split_whitespace().rev().take(2).collect::<Vec<_>>(), ["k=v", "-"], "PROPS k=v, FLAGS -: {row}");
    assert!(!text.contains("expires="), "{text}");
    assert!(!text.contains("default="), "{text}");
}

/// `slicefs root create <store> <extra...>`.
fn create(store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["root".as_ref(), "create".as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

/// ROOT-01, tracer of the write path: `root create` through the binary
/// prints one UUIDv7, and `root list` reads the new branch back. Its target
/// is a commit with no parent whose tree holds only the root directory.
#[test]
fn create_prints_a_v7_id_and_list_shows_the_branch() {
    let (_dir, store, main) = seeded();
    let out = create(&store, &["--name", "dev"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let line = text.trim_end_matches('\n');
    assert_eq!(line.len(), 36, "{text:?}");
    let id = RefId::parse(line).expect("a ref ID");
    assert_eq!(line.as_bytes()[14], b'7', "a UUIDv7: {line}");

    let v = list_json(&store);
    let refs = v["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 2, "{v}");
    let m = refs.iter().find(|r| r["id"] == main.to_string()).expect("main is listed");
    assert_eq!((m["name"].as_str(), m["default"].as_bool()), (Some("main"), Some(true)), "{m}");
    let dev = refs.iter().find(|r| r["id"] == id.to_string()).expect("dev is listed");
    assert_eq!(dev["kind"], "branch");
    assert_eq!(dev["name"], "dev");
    assert_eq!(dev["default"], false);
    assert_eq!(dev["mounted"], false);
    assert!(dev["parent"].is_null() && dev["expires_at"].is_null(), "{dev}");
    let target = dev["target"].as_str().unwrap();
    assert_eq!(target.len(), 66);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert!(dev["created_at"].as_u64().unwrap().abs_diff(now) < 120, "{dev}");

    // The target: a commit with no parent, over a tree of the root directory
    // alone.
    let entry = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.get(&id).cloned().unwrap();
    assert_eq!(entry.target.to_hex(), target);
    assert_ne!(entry.target, head(&store).commit, "a new commit, not the head");
    let io = Arc::new(Mutex::new(content::store_io_read_only(&store).unwrap()));
    let cs = Arc::clone(io.lock().unwrap().store());
    let commit = metadata::commit::read_commit(&mut metadata::store_io::NodeReader(cs), &entry.target).unwrap();
    assert!(commit.parents.is_empty(), "{commit:?}");
    let tree = metadata::store::DictMetadataStore::load_from_root(io, &commit.tree).unwrap();
    let mut names: Vec<String> = tree.list_directory(1).unwrap().into_iter().map(|e| e.name).collect();
    names.sort();
    assert_eq!(names, [".", ".."]);
}

/// The names and sizes of the segment files of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::segment_paths(store)
        .into_iter()
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(&p).unwrap().len()))
        .collect()
}

/// The entries of the segment file `path`.
fn segment_entries(path: &Path) -> Vec<metadata::segment::SegmentEntry> {
    metadata::segment::SegmentReader::open(path).unwrap().collect()
}

/// Spike (research assumption A1): an offline commit after `attach_refs`
/// with a `NoWal` log keeps the owner and the head, and the store still
/// mounts. The commit really ran: it deleted every older segment, and it
/// leaves what any commit leaves (a segment with the root, then one that
/// holds only the `Cut` record that starts the next log), so a second
/// command does not add to it.
#[test]
fn an_offline_commit_keeps_the_owner_and_the_store_mounts() {
    use metadata::segment::SegmentEntry;
    let (_dir, store, main) = seeded();
    let before = head(&store);
    let first_old = common::segment_paths(&store);
    let out = create(&store, &["--name", "dev"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let segs = common::segment_paths(&store);
    assert_eq!(segs.len(), 2, "{:?}", segment_listing(&store));
    for p in &first_old {
        assert!(!p.exists(), "the commit must delete the older segment {}", p.display());
    }
    assert!(matches!(segment_entries(&segs[0]).as_slice(), [SegmentEntry::RootUpdate(_)]), "the first segment holds the root");
    assert!(matches!(segment_entries(&segs[1]).as_slice(), [SegmentEntry::Cut { .. }]), "the second holds only a Cut");
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let after = state.head.expect("a head");
    assert_eq!((after.owner, after.commit, after.root), (before.owner, before.commit, before.root));
    assert_eq!(after.owner, main);
    assert!(state.log.is_empty(), "the commit leaves no log");
    assert_eq!(state.registry.len(), 2);

    // A second command: no build-up, and the first command's files are gone.
    let second_old = common::segment_paths(&store);
    let out = create(&store, &["--name", "dev2"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(common::segment_paths(&store).len(), 2, "{:?}", segment_listing(&store));
    for p in &second_old {
        assert!(!p.exists(), "the commit must delete the older segment {}", p.display());
    }
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert_eq!((state.head.unwrap().owner, state.registry.len(), state.log.is_empty()), (main, 3, true));

    let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("the store mounts after an offline commit");
    started.stop();
}

/// T-33-01: a crash left a write log. `root create` commits nothing, keeps
/// every old segment, and the next mount replays the log with the new ref.
#[test]
fn a_pending_write_log_is_kept_and_replays() {
    let (_dir, store, _main) = seeded();
    {
        let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
        let mut meta = common::load_attached(&store, io.clone());
        meta.set_wal(create_wal(WalConfig::PerOp, &store, next_segment(&store)).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        // Through the handlers, which log each request (the `test_*` calls do not).
        let (ino, fh) = match handlers::handle_create(&fs, 1, "pending.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
            handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
            _ => panic!("create pending.txt"),
        };
        assert!(matches!(handlers::handle_write(&fs, fh, 0, b"not committed"), handlers::WriteResult::Ok(_)));
        assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok));
        fs.meta().flush_wal().unwrap();
        std::mem::forget(fs); // a crash: no commit, no destroy
    }
    let old = common::segment_paths(&store);
    assert!(!metadata::segment::scan_store(&store.join("segments")).unwrap().log.is_empty(), "the crash left a log");

    let out = create(&store, &["--name", "late"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    for p in &old {
        assert!(p.exists(), "{} was deleted by an offline command", p.display());
    }
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert!(!state.log.is_empty(), "the log must stay");
    assert!(state.registry.iter().any(|e| e.props.get("name").map(String::as_str) == Some("late")));

    let fs = common::reload_and_replay(&store);
    assert!(common::dump(&fs).contains_key("/pending.txt"), "the write was lost");
    assert!(fs.meta().registry().iter().any(|e| e.props.get("name").map(String::as_str) == Some("late")), "the new ref was lost");
}

/// T-33-02: while the store is held, a changing command refuses and writes
/// nothing.
#[test]
fn mutating_commands_are_refused_while_the_store_is_in_use() {
    let (_dir, store, _main) = seeded();
    let before = segment_listing(&store);
    let _held = header::lock_offline(&store).unwrap();
    let out = create(&store, &["--name", "dev"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("in use") && err.contains("later release"), "{err}");
    assert_eq!(segment_listing(&store), before);
}

/// REG-04: a refused name is refused before anything is written.
#[test]
fn bad_names_are_refused_and_write_nothing() {
    let (_dir, store, _main) = seeded();
    let before = segment_listing(&store);
    let registry = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.encode_checkpoint();
    let uuid = RefId::new_v7(1_700_000_000_000, [1; 10]).to_string();
    let long = "a".repeat(256);
    let cases: [(&str, &str); 5] = [
        ("", "empty"),
        ("-x", "start with '-'"),
        ("a\u{7}", "control character"),
        (long.as_str(), "at most 255 bytes"),
        (uuid.as_str(), "look like a ref ID"),
    ];
    for (name, rule) in cases {
        let out = create(&store, &["--name", name]);
        assert_eq!(out.status.code(), Some(1), "name {name:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(rule), "name {name:?}: {err}");
        assert_eq!(segment_listing(&store), before, "name {name:?}");
        let now = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.encode_checkpoint();
        assert_eq!(now, registry, "name {name:?}");
    }
}
