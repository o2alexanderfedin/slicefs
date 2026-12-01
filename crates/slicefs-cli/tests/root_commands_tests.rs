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

/// WR-01: a ref is named like the ID prefix that `root list` would show for
/// another ref. The list shows a longer prefix, so the text that a user
/// copies from the list selects the ref of the line, and `root delete` of
/// it deletes that ref, not the one with the name.
#[test]
fn a_name_never_shadows_a_listed_prefix() {
    let (_dir, store, _main) = seeded();
    // The two IDs differ in their 3rd hex digit, and the seeded ID is from
    // today, so 6 digits of `listed` are unique among the IDs.
    let listed_id = RefId::new_v7(1_600_000_000_000, [7; 10]);
    let six = listed_id.hex()[..6].to_owned();
    let named_id = RefId::new_v7(1_900_000_000_000, [8; 10]);
    {
        let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
        let mut meta = common::load_attached(&store, io.clone());
        meta.set_wal(create_wal(WalConfig::PerOp, &store, next_segment(&store)).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        for (id, name) in [(listed_id, "listed"), (named_id, six.as_str())] {
            let target = fs.meta().head_commit().unwrap();
            let props = [("name".to_owned(), name.to_owned())].into_iter().collect();
            fs.meta().put_ref(RefEntry { id, kind: RefKind::Branch, target, created_at: 1_700_000_000, parent: None, props }).unwrap();
        }
        fs.meta().commit().unwrap();
        fs.meta().shutdown_wal().unwrap();
        fs.content().close().unwrap();
    }

    let short = listed(&store, &listed_id)["id_short"].as_str().unwrap().to_owned();
    assert_eq!(short, listed_id.hex()[..7], "one digit past the name {six}");
    let out = slicefs(&["root".as_ref(), "list".as_ref(), store.as_os_str()]);
    let text = String::from_utf8(out.stdout).unwrap();
    let row = text.lines().find(|l| l.contains("listed")).unwrap();
    assert!(row.starts_with(&format!("{short} ")), "{text}");

    let out = root("delete", &store, &[&short]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with(&format!("deleted {listed_id} (listed)")), "{}", String::from_utf8_lossy(&out.stdout));
    let reg = registry_of(&store);
    assert!(reg.get(&listed_id).is_none() && reg.get(&named_id).is_some(), "the delete hit the wrong ref");
}

/// `slicefs <args>` with stdout on a pipe that nobody reads: the read end is
/// closed before the start, so the first write fails with `EPIPE`.
fn with_closed_stdout(args: &[&std::ffi::OsStr]) -> Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .stdout(writer)
        .stderr(std::process::Stdio::piped())
        .output()
        .expect("run slicefs")
}

/// IN-07: a closed stdout (`root list | head -1`) is not a crash. The root and
/// pin commands stop with exit code 0 and print nothing on stderr; a command
/// that changes the store has done its change.
#[test]
fn a_closed_stdout_exits_0() {
    let (_dir, store, _main) = seeded();
    let s = store.as_os_str();
    let before = registry_of(&store).len();
    for args in [
        vec!["root".as_ref(), "list".as_ref(), s],
        vec!["--json".as_ref(), "root".as_ref(), "list".as_ref(), s],
        vec!["pin".as_ref(), "list".as_ref(), s],
        vec!["root".as_ref(), "log".as_ref(), s, "main".as_ref()],
        vec!["--json".as_ref(), "root".as_ref(), "log".as_ref(), s, "main".as_ref()],
        vec!["root".as_ref(), "create".as_ref(), s],
        vec!["pin".as_ref(), "add".as_ref(), s, "--ref".as_ref(), "main".as_ref()],
    ] {
        let out = with_closed_stdout(&args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(out.stderr.is_empty(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(registry_of(&store).len(), before + 2, "the create and the pin add were done");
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
    assert!(err.contains("is in use: another command (gc, seed, rehash, root or pin) runs now"), "{err}");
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

// ── root set, root unset, root clone (33-05) ──────────────────────────────────

/// `slicefs <args>` with plain strings.
fn run(args: &[&str]) -> Output {
    let args: Vec<&std::ffi::OsStr> = args.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }).collect();
    slicefs(&args)
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["root".as_ref(), sub.as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

/// The text of stderr, with a check that the command exited with `code`.
fn failed(out: &Output, code: i32) -> String {
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(code), "stdout: {} stderr: {err}", String::from_utf8_lossy(&out.stdout));
    err
}

/// `root create --name <name>`: the new ID.
fn create_named(store: &Path, name: &str) -> RefId {
    let out = create(store, &["--name", name]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).expect("a ref ID")
}

/// The ref `id` in `root list --json`.
fn listed(store: &Path, id: &RefId) -> serde_json::Value {
    list_json(store).get("refs").and_then(|r| r.as_array()).unwrap().iter().find(|r| r["id"] == id.to_string()).cloned().expect("the ref is listed")
}

/// What an offline property change must not touch: the head commit, the
/// target of every ref, and the number of objects of the closed store.
fn identity(store: &Path) -> (slicefs_traits::key::ObjectKey, Vec<(RefId, slicefs_traits::key::ObjectKey)>, u64) {
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let targets = state.registry.iter().map(|e| (e.id, e.target)).collect();
    let objects = content::open_read_only(store).unwrap().stats().objects;
    (state.head.unwrap().commit, targets, objects)
}

/// ROOT-03, T-33-15: set and unset change one property with one `RefPut` at
/// the same target. No commit hash, no ref target and no object changes; a
/// rename is `set name`; the owner ref keeps its properties through the
/// commit that ends the command.
#[test]
fn set_and_unset_change_properties_and_no_commit_hash() {
    let (_dir, store, main) = seeded();
    let dev = create_named(&store, "dev");
    let before = identity(&store);

    let out = root("set", &store, &["dev", "note", "hello world"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("ref {dev}: note set\n"));
    assert_eq!(listed(&store, &dev)["props"]["note"], "hello world");

    let short = listed(&store, &dev)["id_short"].as_str().unwrap().to_owned();
    let out = root("set", &store, &[&short, "name", "dev2"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let r = listed(&store, &dev);
    assert_eq!((r["name"].as_str(), r["props"]["note"].as_str()), (Some("dev2"), Some("hello world")), "{r}");
    // The old name is gone: it selects nothing now.
    assert!(failed(&root("set", &store, &["dev", "x", "y"]), 1).contains("no ref matches"));

    // The owner ref: its property change survives the commit of the command.
    let out = root("set", &store, &["main", "note", "owner"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(listed(&store, &main)["props"]["note"], "owner");
    assert_eq!(listed(&store, &main)["default"], true);

    let out = run(&["--json", "root", "unset", &store.to_string_lossy(), "dev2", "note"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["id"].as_str(), v["key"].as_str(), v["value"].is_null()), (Some(dev.to_string().as_str()), Some("note"), true), "{v}");
    let out = root("unset", &store, &["main", "note"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("ref {main}: note removed\n"));

    let r = listed(&store, &dev);
    assert_eq!(r["name"], "dev2");
    assert!(r["props"].get("note").is_none(), "{r}");
    assert!(listed(&store, &main)["props"].get("note").is_none());
    assert_eq!(identity(&store), before, "a property change must not change a commit, a target or an object");
}

/// ROOT-03, CONTEXT [Default branch]: `set <ref> default` moves the default
/// (the old one loses it, also after a fresh scan); `unset <ref> default`
/// leaves the store with no default.
#[test]
fn set_default_moves_the_default_and_unset_clears_it() {
    let (_dir, store, main) = seeded();
    let dev = create_named(&store, "dev");
    let scan_default = || metadata::segment::scan_store(&store.join("segments")).unwrap().registry.default_ref();
    let flags = || (listed(&store, &main)["default"].as_bool().unwrap(), listed(&store, &dev)["default"].as_bool().unwrap());
    assert_eq!((flags(), scan_default()), ((true, false), Some(main)));

    let out = root("set", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!((flags(), scan_default()), ((false, true), Some(dev)));
    assert!(listed(&store, &main)["props"].get("default").is_none(), "the old default lost the property");

    let out = root("unset", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("no default branch"), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!((flags(), scan_default()), ((false, false), None));
    // A branch that is not the default has no default to unset.
    assert!(failed(&root("unset", &store, &["main", "default"]), 1).contains("has no property default"));

    let out = root("set", &store, &["main", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!((flags(), scan_default()), ((true, false), Some(main)));
}

/// ROOT-03, T-33-16, [Research OQ5]: a refused change writes nothing.
#[test]
fn reserved_and_bad_keys_are_refused() {
    let (_dir, store, _main) = seeded();
    create_named(&store, "dev");
    let before = segment_listing(&store);
    let registry = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.encode_checkpoint();
    let long_key = "k".repeat(65);
    let long_value = "v".repeat(1025);
    let cases: [(&[&str], &str); 10] = [
        (&["set", "dev", "default", "x"], "takes no value"),
        (&["set", "dev", "expires", "5"], "pin add --ttl"),
        (&["unset", "dev", "expires"], "has no property expires"),
        (&["set", "dev", "name", "-bad"], "start with '-'"),
        (&["set", "dev", "name", ""], "must not be empty"),
        (&["set", "dev", "name"], "needs a value"),
        (&["set", "dev", "note"], "needs a value"),
        (&["set", "dev", &long_key, "v"], "1 to 64 bytes"),
        (&["set", "dev", "note", &long_value], "at most 1024 bytes"),
        (&["set", "dev", "", "v"], "1 to 64 bytes"),
    ];
    for (args, text) in cases {
        let (sub, rest) = args.split_first().unwrap();
        let err = failed(&root(sub, &store, rest), 1);
        assert!(err.contains(text), "{args:?}: {err}");
        assert_eq!(segment_listing(&store), before, "{args:?}");
        let now = metadata::segment::scan_store(&store.join("segments")).unwrap().registry.encode_checkpoint();
        assert_eq!(now, registry, "{args:?}");
    }
    // `unset` of a key the ref lacks writes nothing either.
    assert!(failed(&root("unset", &store, &["dev", "nokey"]), 1).contains("has no property nokey"));
    assert_eq!(segment_listing(&store), before);
}

/// REG-04, T-33-18: a selector resolves to one ref or fails with a clear
/// message, and a failure writes nothing.
#[test]
fn selectors_resolve_or_fail_clearly() {
    let (_dir, store, _main) = seeded();
    let a = create_named(&store, "x");
    let b = create_named(&store, "x");
    let before = segment_listing(&store);

    let err = failed(&root("set", &store, &["x", "note", "v"]), 1);
    assert!(err.contains("ambiguous"), "{err}");
    assert!(err.contains(&a.to_string()) && err.contains(&b.to_string()), "both candidates are listed: {err}");
    assert_eq!(segment_listing(&store), before);

    let err = failed(&root("set", &store, &[&a.hex()[..5], "note", "v"]), 1);
    assert!(err.contains("too short"), "{err}");
    let err = failed(&root("unset", &store, &["nosuchref", "note"]), 1);
    assert!(err.contains("no ref matches"), "{err}");
    assert_eq!(segment_listing(&store), before);

    // A full ID works, and so does a long prefix.
    let out = root("set", &store, &[&a.to_string(), "note", "a"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = root("set", &store, &[&b.hex()[..16], "note", "b"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!((listed(&store, &a)["props"]["note"].as_str(), listed(&store, &b)["props"]["note"].as_str()), (Some("a"), Some("b")));
}

/// ROOT-04, T-33-17: a clone is a new branch at the commit of its source,
/// with that commit as parent, no copied property, and no new object.
#[test]
fn clone_is_o1_with_the_source_commit_as_parent() {
    let (_dir, store, main) = seeded();
    let main_target = head(&store).commit;
    let before = identity(&store).2;

    let out = root("clone", &store, &["main", "--name", "feat"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    let line = text.trim_end_matches('\n');
    assert_eq!(line.len(), 36, "{text:?}");
    let id = RefId::parse(line).expect("a ref ID");
    assert_eq!(line.as_bytes()[14], b'7', "a UUIDv7: {line}");
    assert_ne!(id, main);

    let r = listed(&store, &id);
    assert_eq!((r["kind"].as_str(), r["name"].as_str(), r["default"].as_bool()), (Some("branch"), Some("feat"), Some(false)), "{r}");
    assert_eq!(r["target"], main_target.to_hex());
    assert_eq!(r["parent"], main_target.to_hex());
    assert_eq!(r["props"], serde_json::json!({ "name": "feat" }), "no property of the source is copied");
    assert!(r["expires_at"].is_null());
    assert_eq!(identity(&store).2, before, "a clone writes no object");
    // The source is as it was.
    let m = listed(&store, &main);
    assert_eq!((m["name"].as_str(), m["default"].as_bool(), m["target"].as_str()), (Some("main"), Some(true), Some(main_target.to_hex().as_str())), "{m}");

    // `--json` prints the ID and the target; no name gives no property.
    let out = run(&["--json", "root", "clone", &store.to_string_lossy(), "feat"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["target"], main_target.to_hex());
    let nameless = listed(&store, &RefId::parse(v["id"].as_str().unwrap()).unwrap());
    assert_eq!(nameless["props"], serde_json::json!({}), "{nameless}");
    assert_eq!(identity(&store).2, before);
}

/// ROOT-04: a clone is a branch or a tag; the source can be of any kind; a
/// tag is no default; a bad name or kind writes nothing.
#[test]
fn clone_kinds_and_sources() {
    let (_dir, store, _main) = seeded();
    let main_target = head(&store).commit;
    let plant_ids = plant_props(&store, &[(7, RefKind::Pin, "p7", vec![("expires", "1800000000"), ("k", "v")])]);

    let out = root("clone", &store, &["main", "--kind", "tag", "--name", "v1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let tag = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();
    let r = listed(&store, &tag);
    assert_eq!((r["kind"].as_str(), r["target"].as_str(), r["parent"].as_str()), (Some("tag"), Some(main_target.to_hex().as_str()), Some(main_target.to_hex().as_str())));

    // A branch from a tag.
    let out = root("clone", &store, &["v1", "--name", "from-tag"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let from_tag = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();
    let r = listed(&store, &from_tag);
    assert_eq!((r["kind"].as_str(), r["target"].as_str()), (Some("branch"), Some(main_target.to_hex().as_str())));

    // A clone of a pin copies neither `expires` nor `k`.
    let out = root("clone", &store, &[&plant_ids[0].to_string(), "--name", "from-pin"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let from_pin = listed(&store, &RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap());
    assert_eq!(from_pin["props"], serde_json::json!({ "name": "from-pin" }), "{from_pin}");
    assert!(from_pin["expires_at"].is_null());

    // A tag is never the default.
    assert!(failed(&root("set", &store, &["v1", "default"]), 1).contains("only a branch"));
    let before = segment_listing(&store);
    // A pin is no kind of clone: clap refuses it.
    failed(&root("clone", &store, &["main", "--kind", "pin"]), 2);
    // A bad name, a missing source: nothing is written.
    assert!(failed(&root("clone", &store, &["main", "--name", "-x"]), 1).contains("start with '-'"));
    assert!(failed(&root("clone", &store, &["nosuchref"]), 1).contains("no ref matches"));
    assert_eq!(segment_listing(&store), before);
}

/// Move the owner branch of `store` one commit on: a file written through
/// the library, then a commit, as a mount does.
fn move_main(store: &Path, file: &str) {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    let (ino, fh) = fs.test_create(1, file, 0o644, 0, 0, 0).unwrap();
    fs.test_write(fh, 0, b"later").unwrap();
    fs.test_release(ino, fh).unwrap();
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
}

/// ROOT-04: after a clone, the owner branch moves on and the clone stays at
/// the old commit; a change of the clone leaves the source alone.
#[test]
fn clone_and_source_change_independently() {
    let (_dir, store, main) = seeded();
    let old = head(&store).commit;
    let out = root("clone", &store, &["main", "--name", "feat"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let feat = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();

    move_main(&store, "b.txt");
    let new = head(&store).commit;
    assert_ne!(new, old, "the owner branch moved");
    assert_eq!(listed(&store, &main)["target"], new.to_hex());
    let f = listed(&store, &feat);
    assert_eq!((f["target"].as_str(), f["parent"].as_str()), (Some(old.to_hex().as_str()), Some(old.to_hex().as_str())), "the clone stays at the old commit");

    // The clone changes; the source does not.
    let out = root("set", &store, &["feat", "name", "f2"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (m, f) = (listed(&store, &main), listed(&store, &feat));
    assert_eq!((m["name"].as_str(), m["target"].as_str()), (Some("main"), Some(new.to_hex().as_str())), "{m}");
    assert_eq!((f["name"].as_str(), f["target"].as_str()), (Some("f2"), Some(old.to_hex().as_str())), "{f}");

    // A clone of the moved source starts at the new commit, with the new
    // parent; the first clone is not affected.
    let out = root("clone", &store, &["main", "--name", "feat2"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let feat2 = listed(&store, &RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap());
    assert_eq!((feat2["target"].as_str(), feat2["parent"].as_str()), (Some(new.to_hex().as_str()), Some(new.to_hex().as_str())));
    assert_eq!(listed(&store, &feat)["target"], old.to_hex());
}

// ── root delete (33-06) ───────────────────────────────────────────────────────

/// The refs of `store` as the library reads them: ID, target, properties.
fn registry_of(store: &Path) -> metadata::registry::Registry {
    metadata::segment::scan_store(&store.join("segments")).unwrap().registry
}

/// The text of the failure of a mount start (the mount must fail).
fn start_error(store: &Path) -> String {
    match slicefs_cli::mount::start(store, &slicefs_cli::mount::StartArgs::default(), None) {
        Ok(started) => {
            started.stop();
            panic!("the mount must be refused");
        }
        Err(e) => e.to_string(),
    }
}

/// ROOT-05, T-33-22: delete prints the last commit of the ref, writes one
/// removal and frees no object (the next GC does). The lock file of the ref
/// is gone after the delete.
#[test]
fn delete_prints_the_last_commit_and_frees_nothing() {
    let (_dir, store, main) = seeded();
    let dev = create_named(&store, "dev");
    let target = listed(&store, &dev)["target"].as_str().unwrap().to_owned();
    assert_eq!(target.len(), 66);
    let before = identity(&store);

    let out = root("delete", &store, &["dev"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("deleted {dev} (dev); last commit {target}\n"));
    let refs = list_json(&store);
    let ids: Vec<&str> = refs["refs"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [main.to_string()], "only main is left: {refs}");
    let after = identity(&store);
    assert_eq!(after.0, before.0, "the head commit is the same");
    assert_eq!(after.2, before.2, "no object is freed by a delete");
    assert!(!RootLock::path(&store, &dev).exists(), "the lock file of the deleted ref is removed");

    // The JSON form, with a ref that has no name.
    let out = create(&store, &[]);
    let anon = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();
    let target = listed(&store, &anon)["target"].as_str().unwrap().to_owned();
    let out = root("delete", &store, &[&anon.to_string(), "--json"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["deleted"].as_str(), v["last_commit"].as_str()), (Some(anon.to_string().as_str()), Some(target.as_str())), "{v}");
    assert!(v["gc"].is_null(), "{v}");
    assert_eq!(registry_of(&store).len(), 1);
}

/// ROOT-05: the default branch and the last branch need `--force`. A
/// refusal writes nothing. A forced delete of the default leaves a store with
/// no default branch, and a mount of it names the repair.
#[test]
fn delete_refuses_the_default_and_the_last_branch_without_force() {
    let (_dir, store, main) = seeded();
    let listing = segment_listing(&store);
    let checkpoint = registry_of(&store).encode_checkpoint();
    let err = failed(&root("delete", &store, &["main"]), 1);
    assert!(err.contains("--force") && err.contains("default branch") && err.contains("last branch"), "{err}");
    assert_eq!(segment_listing(&store), listing);
    assert_eq!(registry_of(&store).encode_checkpoint(), checkpoint);

    // A tag is never "the last branch": it goes without --force.
    let out = root("clone", &store, &["main", "--name", "v1", "--kind", "tag"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let out = root("delete", &store, &["v1"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // Two branches; dev is the default: refused, then forced.
    let dev = create_named(&store, "dev");
    let out = root("set", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let listing = segment_listing(&store);
    let err = failed(&root("delete", &store, &["dev"]), 1);
    assert!(err.contains("--force") && err.contains("default branch") && !err.contains("last branch"), "{err}");
    assert_eq!(segment_listing(&store), listing);

    let out = root("delete", &store, &["dev", "--force"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let registry = registry_of(&store);
    assert!(registry.get(&dev).is_none());
    assert!(registry.get(&main).is_some());
    assert_eq!(registry.default_ref(), None, "the store has no default branch");
    assert!(list_json(&store)["refs"].as_array().unwrap().iter().all(|r| r["default"] == false));
    let err = start_error(&store);
    assert!(err.contains("root set") && err.contains("default"), "{err}");
}

/// MNT-02, T-33-19: a ref whose lock is held is not deleted. Nothing is
/// written. After the holder lets go, the delete works.
#[test]
fn delete_refuses_a_mounted_ref() {
    let (_dir, store, _main) = seeded();
    let dev = create_named(&store, "dev");
    let listing = segment_listing(&store);
    let checkpoint = registry_of(&store).encode_checkpoint();
    let held = RootLock::try_acquire(&store, &dev, false).unwrap().expect("the lock is free");
    let err = failed(&root("delete", &store, &["dev"]), 1);
    assert!(err.contains("mounted"), "{err}");
    assert_eq!(segment_listing(&store), listing);
    assert_eq!(registry_of(&store).encode_checkpoint(), checkpoint);
    assert!(RootLock::path(&store, &dev).exists(), "the lock file of a held ref stays");

    drop(held);
    let out = root("delete", &store, &["dev"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(registry_of(&store).get(&dev).is_none());
}

/// ROOT-05, research OQ1: `--force` of the owner branch (here also the
/// default) writes owner NIL first. The head commit stays; the store scans
/// and lists; a mount names `root set ... default`, and after that repair the
/// store mounts.
#[test]
fn forced_delete_of_the_owner_detaches_the_head() {
    let (_dir, store, main) = seeded();
    let dev = create_named(&store, "dev");
    let before = head(&store);
    assert_eq!(before.owner, main);

    // Without --force the owner is the default branch: refused.
    assert!(failed(&root("delete", &store, &["main"]), 1).contains("--force"));
    let out = root("delete", &store, &["main", "--force"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains(&before.commit.to_hex()), "the last commit is printed");

    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let after = state.head.expect("a head");
    assert_eq!((after.owner, after.commit, after.root), (RefId::NIL, before.commit, before.root));
    assert!(state.registry.get(&main).is_none());
    assert!(state.registry.get(&dev).is_some());
    assert_eq!(state.registry.default_ref(), None);
    assert!(state.log.is_empty());
    assert!(!RootLock::path(&store, &main).exists());

    let err = start_error(&store);
    assert!(err.contains("root set") && err.contains("default"), "{err}");
    assert!(!store.join("mount.lock").exists(), "a refused mount leaves no crash marker");

    let out = root("set", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("the store mounts after the repair");
    started.stop();
}

/// An owner branch that is not the default and not the last branch needs no
/// `--force`; the head is detached all the same, and the default stays.
#[test]
fn delete_of_a_non_default_owner_detaches_the_head_and_keeps_the_default() {
    let (_dir, store, main) = seeded();
    let dev = create_named(&store, "dev");
    let out = root("set", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let before = head(&store);
    let out = root("delete", &store, &["main"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    let after = state.head.unwrap();
    assert_eq!((after.owner, after.commit), (RefId::NIL, before.commit));
    assert!(state.registry.get(&main).is_none());
    assert_eq!(state.registry.default_ref(), Some(dev));
    let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("a store with a default mounts");
    started.stop();
}

// ── root delete under stress (33-06, task 2) ──────────────────────────────────

/// Open `store` as an offline command does, to build a crash state with the
/// library: attached as the scan says, a write log at the next segment that
/// drops request records and syncs every ref record.
fn open_builder(store: &Path) -> (metadata::store::DictMetadataStore, Arc<Mutex<metadata::store_io::StoreIo>>) {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::NoWal, store, next_segment(store)).unwrap());
    (meta, io)
}

/// Shut down as a command that ends: close the write log and the chunk store,
/// with no commit.
fn close_builder(meta: metadata::store::DictMetadataStore, io: Arc<Mutex<metadata::store_io::StoreIo>>) {
    meta.shutdown_wal().unwrap();
    let cs = Arc::clone(io.lock().unwrap().store());
    cs.close().unwrap();
}

/// The node ID of the header of `store` (`load_attached` reads it the same way).
fn node_id(store: &Path) -> [u8; 16] {
    header::read(store).unwrap().map(|text| header::parse(store, &text).unwrap()).and_then(|h| h.node()).unwrap()
}

/// Leave a write log as a crash does: a file written through the handlers,
/// logged, never committed.
fn leave_a_crash_log(store: &Path) {
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(create_wal(WalConfig::PerOp, store, next_segment(store)).unwrap());
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    let (ino, fh) = match handlers::handle_create(&fs, 1, "pending.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create pending.txt"),
    };
    assert!(matches!(handlers::handle_write(&fs, fh, 0, b"not committed"), handlers::WriteResult::Ok(_)));
    assert!(matches!(handlers::handle_release(&fs, ino, fh), handlers::EmptyResult::Ok));
    fs.meta().flush_wal().unwrap();
    std::mem::forget(fs); // a crash: no commit, no destroy
    assert!(!metadata::segment::scan_store(&store.join("segments")).unwrap().log.is_empty(), "the crash left a log");
}

/// T-33-21: a crash left a write log. A delete of the owner branch and `--gc`
/// are refused and write nothing, because a commit would drop the log. A
/// delete of another ref works and commits nothing; the log still replays.
#[test]
fn owner_delete_and_gc_are_refused_with_a_pending_log() {
    let (_dir, store, main) = seeded();
    leave_a_crash_log(&store);
    let old = common::segment_paths(&store);

    let listing = segment_listing(&store);
    let err = failed(&root("delete", &store, &["main", "--force"]), 1);
    assert!(err.contains("mount the store once"), "{err}");
    assert_eq!(segment_listing(&store), listing, "a refusal writes nothing");

    let dev = create_named(&store, "dev");
    let listing = segment_listing(&store);
    let err = failed(&root("delete", &store, &["dev", "--gc"]), 1);
    assert!(err.contains("--gc") && err.contains("mount the store once"), "{err}");
    assert_eq!(segment_listing(&store), listing, "a refusal writes nothing");
    assert!(registry_of(&store).get(&dev).is_some());

    let out = root("delete", &store, &["dev"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    for p in &old {
        assert!(p.exists(), "{} was deleted by an offline command", p.display());
    }
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert!(!state.log.is_empty(), "the log must stay");
    assert!(state.registry.get(&dev).is_none());
    assert_eq!(state.head.unwrap().owner, main);

    let fs = common::reload_and_replay(&store);
    assert!(common::dump(&fs).contains_key("/pending.txt"), "the write was lost");
    assert!(fs.meta().registry().get(&dev).is_none(), "the delete was lost");
}

/// A seeded store with the file `a.bin` (300 KiB, distinct bytes) in its tree.
fn seeded_with_a_bin() -> (TempDir, PathBuf, Vec<u8>) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let bytes = data(7, 300 << 10);
    std::fs::write(src.join("a.bin"), &bytes).unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    (dir, store, bytes)
}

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

/// The tree of the commit `commit`, as a read-only metadata store.
fn tree_of(cs: &Arc<chunk_store::ChunkStore>, store: &Path, commit: &slicefs_traits::key::ObjectKey) -> metadata::store::DictMetadataStore {
    let mut io = metadata::store_io::NodeReader(Arc::clone(cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(cs))));
    metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap()
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file or its content is gone).
fn file_in(store: &Path, commit: &slicefs_traits::key::ObjectKey, name: &str) -> Option<Vec<u8>> {
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The objects of the file `name` in the tree of the commit `commit`.
fn objects_of(store: &Path, commit: &slicefs_traits::key::ObjectKey, name: &str) -> Vec<chunk_store::ObjectId> {
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).unwrap();
    let manifest = meta.get_manifest(ino).unwrap();
    chunk_store::file::file_objects(&cs, content::to_id(&manifest[0])).unwrap()
}

/// ROOT-04, T-33-22: a clone of a clone keeps its data after the ref it was
/// made from is deleted and a GC runs. The data goes when the last ref that
/// holds it goes.
#[test]
fn a_clone_keeps_its_data_after_the_source_is_deleted_and_gc_runs() {
    let (_dir, store, a_bytes) = seeded_with_a_bin();
    let out = root("clone", &store, &["main", "--name", "src"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let src = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();
    let old = registry_of(&store).get(&src).unwrap().target;

    // The owner branch moves on: a.bin goes, b.bin comes.
    let b_bytes = data(8, 300 << 10);
    {
        let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
        let mut meta = common::load_attached(&store, io.clone());
        meta.set_wal(create_wal(WalConfig::PerOp, &store, next_segment(&store)).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
        fs.simulate_unlink(1, "a.bin").unwrap();
        let (ino, fh) = fs.test_create(1, "b.bin", 0o644, 0, 0, 0).unwrap();
        fs.test_write(fh, 0, &b_bytes).unwrap();
        fs.test_release(ino, fh).unwrap();
        fs.meta().commit().unwrap();
        fs.meta().shutdown_wal().unwrap();
        fs.content().close().unwrap();
    }
    let new = head(&store).commit;
    assert_ne!(new, old);
    assert!(file_in(&store, &new, "a.bin").is_none(), "main no longer has a.bin");

    // keep is cloned from src, after the owner branch moved on.
    let out = root("clone", &store, &["src", "--name", "keep"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let keep = RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).unwrap();
    let a_objects = objects_of(&store, &old, "a.bin");
    assert!(a_objects.len() > 10, "{}", a_objects.len());

    // Delete the source and collect: keep still holds a.bin whole.
    let out = root("delete", &store, &["src", "--gc"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("deleted") && text.contains("GC: kept"), "{text}");
    let registry = registry_of(&store);
    assert!(registry.get(&src).is_none());
    let keep_target = registry.get(&keep).unwrap().target;
    assert_eq!(keep_target, old);
    assert!(file_in(&store, &keep_target, "a.bin").as_deref() == Some(a_bytes.as_slice()), "a.bin of keep is damaged");
    assert!(file_in(&store, &new, "b.bin").as_deref() == Some(b_bytes.as_slice()), "b.bin of main is damaged");
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(a_objects.iter().all(|id| cs.read(id).is_ok()), "an object of a.bin is gone while keep holds it");
    }

    // Delete the last holder and collect: a.bin is freed, b.bin stays.
    let out = root("delete", &store, &["keep", "--gc"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    {
        let cs = content::open_read_only(&store).unwrap();
        assert!(a_objects.iter().all(|id| cs.read(id).is_err()), "an object of a.bin is still in the store");
    }
    assert!(file_in(&store, &new, "b.bin").as_deref() == Some(b_bytes.as_slice()), "b.bin of main is damaged by the GC");
    assert_eq!(registry_of(&store).len(), 1);
}

/// T-33-20: each crash state inside a forced owner delete. The library builds
/// the states in the order of `run_delete`: (A) the commit with owner NIL;
/// (B) the default is cleared; (C) the removal of the ref. A state is a store
/// that scans, lists, names the repair when it is mounted, and mounts after
/// the repair.
#[test]
fn a_crash_inside_a_forced_owner_delete_leaves_a_repairable_store() {
    for state in ['A', 'B', 'C'] {
        let (_dir, store, main) = seeded();
        let dev = create_named(&store, "dev");
        let before = head(&store);
        let main_entry = registry_of(&store).get(&main).cloned().unwrap();
        // The lock file of `main` that step (a) made and the crash left: nobody holds it.
        drop(RootLock::try_acquire(&store, &main, false).unwrap().expect("the lock is free"));

        // Step (b): owner NIL, durable by a commit.
        {
            let (meta, io) = open_builder(&store);
            meta.attach_refs(metadata::store::RefsInit {
                owner: RefId::NIL,
                node_id: node_id(&store),
                head: Some((before.commit, before.root)),
                registry: meta.registry(),
            });
            meta.commit().unwrap();
            close_builder(meta, io);
        }
        let scanned = metadata::segment::scan_store(&store.join("segments")).unwrap();
        let h = scanned.head.expect("a head");
        assert_eq!((h.owner, h.commit, h.root), (RefId::NIL, before.commit, before.root), "state A");
        assert!(scanned.registry.get(&main).is_some(), "state A");
        assert_eq!(scanned.registry.default_ref(), Some(main), "state A");
        let v = list_json(&store);
        let m = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == main.to_string()).unwrap().clone();
        assert_eq!((m["default"].as_bool(), m["mounted"].as_bool()), (Some(true), Some(false)), "state A: {m}");

        if state != 'A' {
            // Step (c): the default is cleared, with no commit after it.
            let (meta, io) = open_builder(&store);
            assert_eq!(meta.owner(), RefId::NIL);
            let mut cleared = main_entry.clone();
            cleared.props.remove("default");
            meta.put_ref(cleared).unwrap();
            close_builder(meta, io);
            let scanned = metadata::segment::scan_store(&store.join("segments")).unwrap();
            assert_eq!(scanned.head.unwrap().owner, RefId::NIL, "state B");
            assert!(scanned.registry.get(&main).is_some(), "state B");
            assert_eq!(scanned.registry.default_ref(), None, "state B");
            let v = list_json(&store);
            let m = v["refs"].as_array().unwrap().iter().find(|r| r["id"] == main.to_string()).unwrap().clone();
            assert_eq!((m["default"].as_bool(), m["mounted"].as_bool()), (Some(false), Some(false)), "state B: {m}");
            let err = start_error(&store);
            assert!(err.contains("root set") && err.contains("default"), "state B: {err}");
        }

        if state == 'C' {
            // Step (d): the removal record, with no commit after it.
            let (meta, io) = open_builder(&store);
            assert!(meta.del_ref(&main).unwrap());
            close_builder(meta, io);
            let scanned = metadata::segment::scan_store(&store.join("segments")).unwrap();
            assert_eq!(scanned.head.unwrap().owner, RefId::NIL, "state C");
            assert!(scanned.registry.get(&main).is_none(), "state C");
            assert!(scanned.registry.get(&dev).is_some(), "state C");
            assert_eq!(scanned.registry.default_ref(), None, "state C");
            let v = list_json(&store);
            assert_eq!(v["refs"].as_array().unwrap().len(), 1, "state C: {v}");
            let err = start_error(&store);
            assert!(err.contains("root set") && err.contains("default"), "state C: {err}");
        }

        // The repair. In state A the store mounts as it is, and the command
        // that crashed can be run again to its end.
        if state == 'A' {
            let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("state A mounts");
            started.stop();
            let out = root("delete", &store, &["main", "--force"]);
            assert!(out.status.success(), "state A: {}", String::from_utf8_lossy(&out.stderr));
            assert!(registry_of(&store).get(&main).is_none(), "state A");
        }
        let out = root("set", &store, &["dev", "default"]);
        assert!(out.status.success(), "state {state}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(registry_of(&store).default_ref(), Some(dev), "state {state}");
        let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).unwrap_or_else(|e| panic!("state {state} does not mount after the repair: {e}"));
        started.stop();
    }
}

/// A store with no ref at all still mounts (the mount refusal is for a store
/// with refs and no default branch): `--force` of the only ref leaves one.
#[test]
fn delete_of_the_only_ref_leaves_a_store_that_still_mounts() {
    let (_dir, store, main) = seeded();
    let out = root("delete", &store, &["main", "--force"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let state = metadata::segment::scan_store(&store.join("segments")).unwrap();
    assert!(state.registry.is_empty());
    assert_eq!(state.head.unwrap().owner, RefId::NIL);
    assert!(state.registry.get(&main).is_none());
    let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("a store with no refs mounts");
    started.stop();
}

/// A store with refs and no default branch is refused by both loaders of a
/// mount (read and write, read only), with the repair in the text. A store
/// that has a default branch loads in both.
#[test]
fn both_mount_loaders_refuse_a_store_with_refs_and_no_default() {
    let (_dir, store, _main) = seeded();
    let out = root("unset", &store, &["main", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let flag = header::Flag { class: header::Class::RoCompat, name: "test-ro-feature".to_owned(), release: "r-test".to_owned() };
    let errors = [
        ("load_store", slicefs_cli::mount::load_store(&store, WalConfig::PerOp, None).map(drop).unwrap_err().to_string()),
        ("load_store_read_only", slicefs_cli::mount::load_store_read_only(&store, &flag).map(drop).unwrap_err().to_string()),
    ];
    for (loader, err) in &errors {
        assert!(err.contains(&format!("slicefs root set {} <ref> default", store.display())), "{loader}: {err}");
        assert!(err.contains("no default branch"), "{loader}: {err}");
    }
    assert!(!store.join("mount.lock").exists(), "a refused mount leaves no crash marker");

    // The repair is an offline command, which this check does not block.
    let out = root("set", &store, &["main", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    slicefs_cli::mount::load_store_read_only(&store, &flag).map(drop).expect("read only loads after the repair");
    let started = slicefs_cli::mount::start(&store, &slicefs_cli::mount::StartArgs::default(), None).expect("mounts after the repair");
    started.stop();
}

// ── root log (33-07) ──────────────────────────────────────────────────────────

/// `slicefs --json root log <store> <sel>` as a value; the command must succeed.
fn log_json(store: &Path, sel: &str) -> serde_json::Value {
    let out = run(&["--json", "root", "log", store.to_str().unwrap(), sel]);
    assert!(out.status.success(), "root log failed: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).expect("root log --json prints one JSON object")
}

/// The lines of `slicefs root log <store> <sel>`; the command must succeed.
fn log_lines(store: &Path, sel: &str) -> Vec<String> {
    let out = root("log", store, &[sel]);
    assert!(out.status.success(), "root log failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().lines().map(str::to_owned).collect()
}

/// The short hash of a commit: hex digits 2..14.
fn short(key: &slicefs_traits::key::ObjectKey) -> String {
    key.to_hex()[2..14].to_owned()
}

/// ROOT-07: the chain of the owner branch, newest first, in text and in JSON.
#[test]
fn log_lists_the_chain_newest_first() {
    let (_dir, store, _main) = seeded();
    let c1 = head(&store).commit;
    move_main(&store, "b.txt");
    let c2 = head(&store).commit;
    move_main(&store, "c.txt");
    let c3 = head(&store).commit;
    assert!(c1 != c2 && c2 != c3 && c1 != c3);

    // Text: one line each; short hash, UTC time, 8 hex digits of the node, message.
    let lines = log_lines(&store, "main");
    assert_eq!(lines.len(), 3, "{lines:?}");
    for (line, want) in lines.iter().zip([&c3, &c2, &c1]) {
        let cols: Vec<&str> = line.split("  ").collect();
        assert_eq!(cols.len(), 4, "{line:?}");
        assert_eq!(cols[0], short(want), "{lines:?}");
        assert!(cols[1].len() == 20 && cols[1].ends_with('Z') && cols[1].as_bytes()[10] == b'T', "{line:?}");
        assert!(cols[2].len() == 8 && cols[2].bytes().all(|b| b.is_ascii_hexdigit()), "{line:?}");
        assert!(!cols[3].is_empty(), "{line:?}");
    }
    assert!(!lines.iter().any(|l| l.contains("(pruned)")), "{lines:?}");

    // JSON: full hashes, newest first, no pruned parent.
    let v = log_json(&store, "main");
    let commits = v["commits"].as_array().unwrap();
    let hashes: Vec<&str> = commits.iter().map(|c| c["commit"].as_str().unwrap()).collect();
    assert_eq!(hashes, [c3.to_hex(), c2.to_hex(), c1.to_hex()], "{v}");
    assert!(hashes.iter().all(|h| h.len() == 66));
    assert!(commits.iter().all(|c| c["node"].as_str().unwrap().len() == 32 && c["time"].is_u64() && c.get("message").is_some()), "{v}");
    assert!(v["pruned"].is_null(), "{v}");
    assert_eq!((v["schema"].as_u64(), v["ref"].as_str().map(str::to_owned)), (Some(1), Some(head(&store).owner.to_string())));
}

/// ROOT-07, CMT-03: a GC frees a parent that no ref holds. The chain then
/// ends with `(pruned)` and the short hash of that parent.
#[test]
fn log_stops_at_a_pruned_parent() {
    let (_dir, store, _main) = seeded();
    let c1 = head(&store).commit;
    move_main(&store, "b.txt");
    let c2 = head(&store).commit;
    let cs = content::open_read_only(&store).unwrap();
    assert!(cs.contains(&metadata::store_io::to_id(&c1)), "the parent is in the store before the GC");
    drop(cs);
    slicefs_cli::gc::gc_report(&store, false).expect("offline gc");
    let cs = content::open_read_only(&store).unwrap();
    assert!(!cs.contains(&metadata::store_io::to_id(&c1)), "the GC freed the parent");
    drop(cs);

    let lines = log_lines(&store, "main");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].starts_with(&short(&c2)), "{lines:?}");
    assert_eq!(lines[1], format!("(pruned) {}", short(&c1)));

    let v = log_json(&store, "main");
    assert_eq!(v["commits"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["commits"][0]["commit"], c2.to_hex());
    assert_eq!(v["pruned"], c1.to_hex(), "{v}");
}

/// ROOT-07: the branch of `root create` has one commit, with no parent.
#[test]
fn log_of_a_new_branch_has_one_commit() {
    let (_dir, store, _main) = seeded();
    let id = create_named(&store, "dev");
    let target = listed(&store, &id)["target"].as_str().unwrap().to_owned();
    for sel in ["dev", &id.to_string()] {
        let lines = log_lines(&store, sel);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with(&target[2..14]) && !lines[0].contains("(pruned)"), "{lines:?}");
    }
    let v = log_json(&store, "dev");
    assert_eq!((v["commits"].as_array().unwrap().len(), v["commits"][0]["commit"].as_str(), v["pruned"].is_null()), (1, Some(target.as_str()), true), "{v}");
    assert_eq!(v["ref"], id.to_string());
}

/// ROOT-07, offline scope: `root log` takes no lock, so it runs while a mount
/// (or `gc`, `seed`, `rehash`) holds the store.
#[test]
fn log_runs_while_the_store_is_in_use() {
    let (_dir, store, _main) = seeded();
    let c1 = head(&store).commit;
    let _held = header::lock_offline(&store).unwrap();
    assert!(header::lock_offline(&store).is_err(), "the store is held");
    let lines = log_lines(&store, "main");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with(&short(&c1)));
}

/// A selector that matches no ref is an error (exit 1) with nothing on
/// stdout, also with `--json`. (A target that is not in the store is an error
/// too; the unit test `walk_log_tells_pruned_from_unreadable` holds it, as a
/// store cannot be built where a ref target is gone.)
#[test]
fn log_errors_print_nothing_on_stdout() {
    let (_dir, store, _main) = seeded();
    for json in [false, true] {
        let mut args = if json { vec!["--json"] } else { vec![] };
        args.extend(["root", "log", store.to_str().unwrap(), "nosuchref"]);
        let out = run(&args);
        assert!(failed(&out, 1).contains("no ref matches"), "json={json}");
        assert!(out.stdout.is_empty(), "json={json}");
    }
}
