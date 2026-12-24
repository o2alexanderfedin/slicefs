//! A repeat of `slicefs seed STORE SRC --name N` through the binary (#623,
//! CLI-04): when the tag N exists, the seed computes the tree of SRC in a
//! hash-only pass and writes nothing to the store. `seed` needs `--name`
//! (CLI-01). Nothing here mounts.

pub mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// More entries than `TREE_FLUSH` (16,384) in one directory: the metadata
/// maps flush and read their nodes back during the build.
const MANY: usize = 16_500;

fn slicefs(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).stdin(std::process::Stdio::null()).output().expect("run slicefs")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `slicefs store create STORE`, which must succeed.
fn create(store: &Path, settings: &[&str]) {
    let out = slicefs(&[&["store", "create", s(store)][..], settings].concat());
    assert_eq!(out.status.code(), Some(0), "store create: {}", text(&out.stderr));
}

/// What a test compares of a store: every file (relative path and size),
/// and the bytes of each file under `name/`, `lease/` and `gc/`.
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    sizes: BTreeMap<PathBuf, u64>,
    bytes: BTreeMap<PathBuf, Vec<u8>>,
}

fn snapshot(store: &Path) -> Snapshot {
    let mut snap = Snapshot { sizes: BTreeMap::new(), bytes: BTreeMap::new() };
    let mut todo = vec![store.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let m = std::fs::symlink_metadata(e.path()).unwrap();
            let rel = e.path().strip_prefix(store).unwrap().to_path_buf();
            if m.is_dir() {
                todo.push(e.path());
                continue;
            }
            snap.sizes.insert(rel.clone(), m.len());
            if ["name", "lease", "gc"].iter().any(|top| rel.starts_with(top)) {
                snap.bytes.insert(rel, std::fs::read(e.path()).unwrap());
            }
        }
    }
    snap
}

/// A source with nested directories, an empty file, a 200 KB file, a
/// symlink and [`MANY`] empty files in one directory.
fn big_source(dir: &Path) -> PathBuf {
    let root = dir.join("src");
    std::fs::create_dir_all(root.join("a/b/c")).unwrap();
    std::fs::write(root.join("a/b/c/deep.txt"), b"deep").unwrap();
    std::fs::write(root.join("empty"), b"").unwrap();
    std::fs::write(root.join("a/big.bin"), (0..200_000u32).map(|n| (n % 251) as u8).collect::<Vec<_>>()).unwrap();
    std::os::unix::fs::symlink("a/big.bin", root.join("link")).unwrap();
    let many = root.join("many");
    std::fs::create_dir(&many).unwrap();
    for n in 0..MANY {
        std::fs::File::create(many.join(format!("f{n:05}"))).unwrap();
    }
    root
}

/// CLI-04: after run 1 made the tag, three repeats of the same command exit
/// 0, print the same text and change no file of the store.
#[test]
fn a_repeat_of_the_same_seed_writes_nothing_and_prints_the_same_text() {
    let _dog = common::watchdog("a_repeat_of_the_same_seed_writes_nothing_and_prints_the_same_text", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = big_source(dir.path());
    let args = ["seed", s(&store), s(&src), "--name", "base"];

    let first = slicefs(&args);
    assert_eq!(first.status.code(), Some(0), "run 1: {}", text(&first.stderr));
    let line = text(&first.stdout);
    assert!(line.ends_with(" base\n") && line.lines().count() == 1, "run 1: {line:?}");
    let after_first = snapshot(&store);

    let mut outputs = Vec::new();
    for run in 2..=4 {
        let out = slicefs(&args);
        assert_eq!(out.status.code(), Some(0), "run {run}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout), line, "run {run}: the ID of the tag of run 1");
        assert_eq!(text(&out.stderr), "note: tag base exists with the same tree; nothing was made\n", "run {run}");
        assert!(snapshot(&store) == after_first, "run {run} changed the store");
        outputs.push((out.stdout, out.stderr));
    }
    assert!(outputs.windows(2).all(|w| w[0] == w[1]), "runs 2 to 4 print the same bytes");
}

/// CLI-01: `seed` with no `--name` is a usage error (exit 2) that names the
/// option, and nothing is made at the store path.
#[test]
fn seed_needs_a_name() {
    let _dog = common::watchdog("seed_needs_a_name", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("a"), b"a").unwrap();
    let out = slicefs(&["seed", s(&store), s(&src)]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("--name <NAME>"), "{}", text(&out.stderr));
    assert!(!store.exists(), "nothing is made at the store path");
}

/// A small source: nested directories, a file of 1 MiB (more than one chunk
/// of every profile below), a hard link and a symlink.
fn small_source(dir: &Path, name: &str, salt: u8) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(root.join("d/e")).unwrap();
    std::fs::write(root.join("d/e/a.txt"), [b'a', salt]).unwrap();
    let big: Vec<u8> = (0..(1u32 << 20)).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8 ^ salt).collect();
    std::fs::write(root.join("big.bin"), big).unwrap();
    std::fs::hard_link(root.join("big.bin"), root.join("d/big-link.bin")).unwrap();
    std::os::unix::fs::symlink("d/e/a.txt", root.join("link")).unwrap();
    root
}

/// A seed of `src` into `store` with `--name name` and `extra`.
fn seed(store: &Path, src: &Path, name: &str, extra: &[&str]) -> Output {
    slicefs(&[&["seed", s(store), s(src), "--name", name][..], extra].concat())
}

/// A seed that must succeed; gives its stdout and stderr.
fn seed_ok(store: &Path, src: &Path, name: &str, extra: &[&str]) -> (String, String) {
    let out = seed(store, src, name, extra);
    assert_eq!(out.status.code(), Some(0), "seed {name} {extra:?}: {}", text(&out.stderr));
    (text(&out.stdout), text(&out.stderr))
}

/// A seed that must be refused with exit 1 and must leave the store as it
/// was; gives its stderr.
fn seed_refused(store: &Path, src: &Path, name: &str, extra: &[&str]) -> String {
    let before = snapshot(store);
    let out = seed(store, src, name, extra);
    assert_eq!(out.status.code(), Some(1), "seed {name} {extra:?}: {}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "seed {name}: no ID line");
    assert!(snapshot(store) == before, "the refused seed {name} {extra:?} changed the store");
    text(&out.stderr)
}

/// The ID of the line `ID NAME` of a seed.
fn id_of(line: &str) -> &str {
    line.split_whitespace().next().unwrap()
}

/// WR-01 of the Phase 53 review: a repeat takes no hold on its tag, so it
/// reads the name again after its pass. A tag that was deleted during the
/// pass is an error that says so, not "nothing was made" with exit 0.
#[test]
fn a_tag_deleted_during_a_repeat_is_an_error() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let _dog = common::watchdog("a_tag_deleted_during_a_repeat_is_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = small_source(dir.path(), "src", 1);
    create(&store, &[]);
    seed_ok(&store, &src, "rel", &[]);
    let app = Arc::new(common::app(None));
    let deleted = Arc::new(AtomicBool::new(false));
    let hook = {
        let (app, store, deleted) = (Arc::clone(&app), store.clone(), Arc::clone(&deleted));
        move || {
            if !deleted.swap(true, Ordering::SeqCst) {
                slicefs_cli::roots::delete(&*app, &store, "rel", false, false).unwrap();
            }
        }
    };
    let hooks = slicefs_cli::seed::SeedHooks { after_file: Some(Arc::new(hook)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::seed::SeedOptions { name: "rel".to_owned(), hooks, ..slicefs_cli::seed::SeedOptions::default() };
    let e = slicefs_cli::seed::run_seed_opts(&*app, &store, &src, &opts).unwrap_err().to_string();
    assert!(deleted.load(Ordering::SeqCst), "the hook deleted the tag during the pass");
    assert!(e.contains("the tag rel was deleted while this command ran; nothing was made"), "{e}");
    assert!(!refs(&store).iter().any(|(_, name)| name == "rel"), "no tag rel: {:?}", refs(&store));
}

/// WR-05 of the Phase 53 review: a repeat keeps its nodes in a folder that
/// is new for the run and private (mode 0700) in the scratch folder, and
/// removes it at the end: after a success and after an error.
#[test]
fn a_repeat_keeps_its_nodes_in_a_private_folder_of_its_own() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};
    let _dog = common::watchdog("a_repeat_keeps_its_nodes_in_a_private_folder_of_its_own", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    seed_ok(&store, &src, "rel", &[]);
    let app = common::app(None);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hook = {
        let (scratch, seen) = (scratch.clone(), Arc::clone(&seen));
        move || {
            let entries: Vec<(String, u32)> = std::fs::read_dir(&scratch)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name().to_string_lossy().into_owned(), e.metadata().unwrap().permissions().mode() & 0o777)
                })
                .collect();
            seen.lock().unwrap().push(entries);
        }
    };
    let hooks = slicefs_cli::seed::SeedHooks { after_file: Some(Arc::new(hook)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::seed::SeedOptions { name: "rel".to_owned(), hooks, scratch: Some(scratch.clone()), ..slicefs_cli::seed::SeedOptions::default() };
    slicefs_cli::seed::run_seed_opts(&app, &store, &src, &opts).unwrap();
    let seen = std::mem::take(&mut *seen.lock().unwrap());
    assert!(!seen.is_empty(), "the hook ran during the pass");
    for entries in &seen {
        assert_eq!(entries.len(), 1, "one folder of the run: {entries:?}");
        assert!(entries[0].0.starts_with("slicefs-seed-repeat-"), "{entries:?}");
        assert_eq!(entries[0].1, 0o700, "the folder is private: {entries:?}");
    }
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0, "the folder is removed after a success");
    let other = small_source(dir.path(), "other", 2);
    let e = slicefs_cli::seed::run_seed_opts(&app, &store, &other, &opts).unwrap_err().to_string();
    assert!(e.contains("is taken by another tree"), "{e}");
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0, "the folder is removed after an error");
}

/// #623: the same name with another tree is refused before any write.
#[test]
fn same_name_other_tree_is_refused_and_writes_nothing() {
    let _dog = common::watchdog("same_name_other_tree_is_refused_and_writes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    seed_ok(&store, &small_source(dir.path(), "a", 1), "n", &[]);
    let err = seed_refused(&store, &small_source(dir.path(), "b", 2), "n", &[]);
    assert_eq!(err, "slicefs seed error: tag n is taken by another tree\n");
}

/// #623: a new name of a tree that tags have already is a new tag, and the
/// note names the oldest of them.
#[test]
fn other_name_same_tree_notes_the_oldest_tag() {
    let _dog = common::watchdog("other_name_same_tree_notes_the_oldest_tag", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    let (a, _) = seed_ok(&store, &src, "A", &[]);
    let out = slicefs(&["root", "clone", s(&store), "A", "--kind", "tag", "--name", "C"]);
    assert_eq!(out.status.code(), Some(0), "root clone: {}", text(&out.stderr));

    let (b, err) = seed_ok(&store, &src, "B", &[]);
    assert!(b.ends_with(" B\n") && id_of(&b) != id_of(&a), "a new tag B: {b:?}");
    assert_eq!(err, "note: the tree is the same as tag A\n");
    let list = text(&slicefs(&["root", "list", s(&store)]).stdout);
    for name in ["A", "B", "C"] {
        assert!(list.lines().any(|l| l.split_whitespace().any(|w| w == name)), "{name} in {list}");
    }
}

/// #623: a new name of a new tree prints no note.
#[test]
fn other_name_other_tree_prints_no_note() {
    let _dog = common::watchdog("other_name_other_tree_prints_no_note", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    seed_ok(&store, &small_source(dir.path(), "a", 1), "A", &[]);
    let (out, err) = seed_ok(&store, &small_source(dir.path(), "b", 2), "B", &[]);
    assert!(out.ends_with(" B\n"), "{out:?}");
    assert_eq!(err, "");
}

/// A deleted tag holds its name until a collector frees it: a seed of the
/// name is refused before any write.
#[test]
fn a_deleted_name_in_its_grace_time_is_taken() {
    let _dog = common::watchdog("a_deleted_name_in_its_grace_time_is_taken", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    seed_ok(&store, &src, "n", &[]);
    let out = slicefs(&["root", "delete", s(&store), "n"]);
    assert_eq!(out.status.code(), Some(0), "root delete: {}", text(&out.stderr));
    let err = seed_refused(&store, &src, "n", &[]);
    assert!(err.starts_with("slicefs seed error: the name n is taken: "), "{err}");
}

/// `--tar-view`: a repeat of a seed with a view is a success; a tag of the
/// same tree with no view refuses a seed with a view.
#[test]
fn a_tar_view_repeat_and_a_tag_with_no_view() {
    let _dog = common::watchdog("a_tar_view_repeat_and_a_tag_with_no_view", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    let (v, _) = seed_ok(&store, &src, "V", &["--tar-view"]);
    let (again, err) = seed_ok(&store, &src, "V", &["--tar-view"]);
    assert_eq!((again.as_str(), err.as_str()), (v.as_str(), "note: tag V exists with the same tree; nothing was made\n"));

    seed_ok(&store, &src, "P", &[]);
    let err = seed_refused(&store, &src, "P", &["--tar-view"]);
    assert_eq!(err, "slicefs seed error: the tag P exists with the same tree but has no tar view; use another name\n");
}

/// The hash-only pass gives the tree of a real seed for every store setting,
/// for `--jobs 1` and `--jobs 8`, with and without `--tar-view`.
#[test]
fn the_same_tree_for_every_store_setting() {
    let _dog = common::watchdog("the_same_tree_for_every_store_setting", LIMIT);
    let dir = TempDir::new().unwrap();
    let src = small_source(dir.path(), "src", 7);
    // Enough names for the metadata trees to have more than one node, so
    // the boundary salt moves their cut points.
    std::fs::create_dir(src.join("names")).unwrap();
    for n in 0..500 {
        std::fs::File::create(src.join(format!("names/n{n:04}"))).unwrap();
    }
    let settings: [&[&str]; 4] = [&[], &["--hash", "sha256"], &["--chunk-profile", "16/64/256"], &["--boundary-salt", "random"]];
    for (n, setting) in settings.iter().enumerate() {
        for view in [&[][..], &["--tar-view"][..]] {
            let store = dir.path().join(format!("store-{n}-{}", view.len()));
            create(&store, setting);
            let (first, _) = seed_ok(&store, &src, "N", &[&["--jobs", "1"][..], view].concat());
            let (again, err) = seed_ok(&store, &src, "N", &[&["--jobs", "8"][..], view].concat());
            assert_eq!(again, first, "{setting:?} {view:?}");
            assert_eq!(err, "note: tag N exists with the same tree; nothing was made\n", "{setting:?} {view:?}");
        }
    }
}

/// A tag whose commit object is no commit is damage of the store: a seed of
/// its name fails with an error that names the tag (not "taken", not "the
/// same tree"), and writes nothing.
#[test]
fn a_tag_whose_commit_does_not_read_is_an_error() {
    let _dog = common::watchdog("a_tag_whose_commit_does_not_read_is_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    seed_ok(&store, &src, "good", &[]);
    {
        let app = common::app(None);
        let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
        let w = storage_engine::Writer::open(refs.store()).unwrap();
        let mut props = metadata::names::Props::new(metadata::names::RefId::new_v7(1_700_000_000_000, [5; 10]), metadata::names::RefKind::Tag, 1_700_000_000);
        props.name = Some("bad".into());
        let junk = w.put(b"no commit object").unwrap();
        w.publish("bad", junk, 0, &props.encode().unwrap()).unwrap();
        w.close().unwrap();
    }
    let err = seed_refused(&store, &src, "bad", &[]);
    assert!(err.starts_with("slicefs seed error: ") && err.contains("the tag bad"), "{err}");
    assert!(!err.contains("is taken") && !err.contains("same tree"), "{err}");
}

/// A tag whose note does not read is damage of the store too: a seed of its
/// name fails with an error that names the tag (not "taken"), and writes
/// nothing.
#[test]
fn a_tag_whose_note_does_not_read_is_an_error() {
    let _dog = common::watchdog("a_tag_whose_note_does_not_read_is_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    seed_ok(&store, &src, "good", &[]);
    {
        let app = common::app(None);
        let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
        let good = refs.resolve("good", |_| true).unwrap();
        let w = storage_engine::Writer::open(refs.store()).unwrap();
        // The good commit, with a note that does not read.
        w.publish("bad", chunk_store::ObjectId(good.commit_key().0), metadata::kinds::K_COMMIT, b"").unwrap();
        w.close().unwrap();
    }
    let err = seed_refused(&store, &src, "bad", &[]);
    assert!(err.starts_with("slicefs seed error: ") && err.contains("the tag bad: its note does not read"), "{err}");
    assert!(!err.contains("is taken") && !err.contains("same tree"), "{err}");
}

/// The kind and the name of each ref of `store` (`root list --json`).
fn refs(store: &Path) -> Vec<(String, String)> {
    let out = slicefs(&["--json", "root", "list", s(store)]);
    assert_eq!(out.status.code(), Some(0), "root list: {}", text(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut rows: Vec<(String, String)> = v["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["kind"].as_str().unwrap().to_owned(), r["engine_name"].as_str().unwrap().to_owned()))
        .collect();
    rows.sort();
    rows
}

/// The names of the entries of `dir` (empty for a missing path).
fn entries(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<String> = rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    out.sort();
    out
}

/// The text of a refused seed or import at a path with no store (CLI-03).
fn no_store_text(cmd: &str, store: &Path) -> String {
    format!("slicefs {cmd} error: no store at {0}; run slicefs store create {0}\n", store.display())
}

/// CLI-03: a seed into a path that does not exist is refused with the
/// `store create` advice, and nothing is made at the path.
#[test]
fn seed_at_a_missing_path_is_refused_and_makes_nothing() {
    let _dog = common::watchdog("seed_at_a_missing_path_is_refused_and_makes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = small_source(dir.path(), "src", 1);
    let out = seed(&store, &src, "N", &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), no_store_text("seed", &store));
    assert!(out.stdout.is_empty());
    assert!(!store.exists(), "nothing is made at the store path");
}

/// CLI-03: a seed into an empty directory is refused the same way, and the
/// directory stays empty.
#[test]
fn seed_into_an_empty_directory_is_refused_and_makes_nothing() {
    let _dog = common::watchdog("seed_into_an_empty_directory_is_refused_and_makes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    std::fs::create_dir(&store).unwrap();
    let src = small_source(dir.path(), "src", 1);
    let out = seed(&store, &src, "N", &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert_eq!(text(&out.stderr), no_store_text("seed", &store));
    assert!(entries(&store).is_empty(), "the directory stays empty: {:?}", entries(&store));
}

/// A seed into a directory of other files is refused with the text of
/// `store create`, and the directory does not change.
#[test]
fn seed_into_a_directory_of_other_files_is_refused() {
    let _dog = common::watchdog("seed_into_a_directory_of_other_files_is_refused", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    std::fs::create_dir(&store).unwrap();
    std::fs::write(store.join("notes.txt"), b"not a store").unwrap();
    let src = small_source(dir.path(), "src", 1);
    let out = seed(&store, &src, "N", &[]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("is not a store: the directory holds other files"), "{}", text(&out.stderr));
    assert_eq!(entries(&store), ["notes.txt"]);
}

/// CLI-03 for `import`: a missing path, an empty directory and a directory
/// of other files are refused, and nothing is made or changed.
#[test]
fn import_with_no_store_is_refused_and_makes_nothing() {
    let _dog = common::watchdog("import_with_no_store_is_refused_and_makes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let tar = dir.path().join("in.tar");
    let out = Command::new("tar").arg("-cf").arg(&tar).arg("-C").arg(small_source(dir.path(), "src", 1)).arg(".").output().unwrap();
    assert!(out.status.success(), "tar: {}", text(&out.stderr));
    let import = |store: &Path| slicefs(&["import", s(store), s(&tar), "--name", "N"]);

    let missing = dir.path().join("missing");
    let out = import(&missing);
    assert_eq!((out.status.code(), text(&out.stderr)), (Some(1), no_store_text("import", &missing)));
    assert!(!missing.exists(), "nothing is made at the store path");

    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let out = import(&empty);
    assert_eq!((out.status.code(), text(&out.stderr)), (Some(1), no_store_text("import", &empty)));
    assert!(entries(&empty).is_empty(), "the directory stays empty: {:?}", entries(&empty));

    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    std::fs::write(other.join("notes.txt"), b"not a store").unwrap();
    let out = import(&other);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(text(&out.stderr).starts_with("slicefs import error: "), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("is not a store: the directory holds other files"), "{}", text(&out.stderr));
    assert_eq!(entries(&other), ["notes.txt"]);
}

/// CLI-01: a store that `store create` made (a header, no ref) takes a
/// seed, which makes the tag of `--name` and no branch.
#[test]
fn a_seed_into_a_new_store_makes_a_tag_and_no_branch() {
    let _dog = common::watchdog("a_seed_into_a_new_store_makes_a_tag_and_no_branch", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    seed_ok(&store, &small_source(dir.path(), "src", 1), "N", &[]);
    assert_eq!(refs(&store), [("tag".to_owned(), "N".to_owned())]);
}

/// CLI-01: the global `--branch` has no effect on `seed`: no branch is made.
#[test]
fn the_global_branch_option_makes_no_branch_on_seed() {
    let _dog = common::watchdog("the_global_branch_option_makes_no_branch_on_seed", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    create(&store, &[]);
    let src = small_source(dir.path(), "src", 1);
    let out = slicefs(&["--branch", "b1", "seed", s(&store), s(&src), "--name", "N"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(refs(&store), [("tag".to_owned(), "N".to_owned())]);
}

/// CLI-03: with `--dedup-from` and no store, the no-store text comes first.
#[test]
fn dedup_from_with_no_store_gets_the_no_store_text() {
    let _dog = common::watchdog("dedup_from_with_no_store_gets_the_no_store_text", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = small_source(dir.path(), "src", 1);
    let out = seed(&store, &src, "N", &["--dedup-from", "X"]);
    assert_eq!((out.status.code(), text(&out.stderr)), (Some(1), no_store_text("seed", &store)));
    assert!(!store.exists(), "nothing is made at the store path");
}

/// The kind and the name of the branch of `app` and of each tag in `tags`,
/// sorted as [`refs`] gives them.
fn branch_and_tags(app: &slicefs_cli::App, tags: &[&str]) -> Vec<(String, String)> {
    use slicefs_cli::HostPlaces;
    let mut want = vec![("branch".to_owned(), app.branch().unwrap())];
    want.extend(tags.iter().map(|t| ("tag".to_owned(), (*t).to_owned())));
    want.sort();
    want
}

/// The test flow helper makes the store, the tag and the branch of this
/// host from a missing path.
#[test]
fn test_flow_makes_a_store_a_tag_and_the_branch_of_this_host() {
    let _dog = common::watchdog("test_flow_makes_a_store_a_tag_and_the_branch_of_this_host", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let app = common::app(None);
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &small_source(dir.path(), "src", 1), "base", None).unwrap();
    assert_eq!(refs(&store), branch_and_tags(&app, &["base"]));
}

/// A second call of the test flow with the same tree makes nothing new.
#[test]
fn test_flow_repeat_makes_nothing_new() {
    let _dog = common::watchdog("test_flow_repeat_makes_nothing_new", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = small_source(dir.path(), "src", 1);
    let app = common::app(None);
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let (list, files) = (refs(&store), snapshot(&store));
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    assert_eq!(refs(&store), list);
    assert!(snapshot(&store) == files, "the repeat changed the store");
}

/// A second tree makes its tag and no second branch: the branch of this
/// host is there already.
#[test]
fn test_flow_second_tree_makes_a_tag_and_no_second_branch() {
    let _dog = common::watchdog("test_flow_second_tree_makes_a_tag_and_no_second_branch", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let app = common::app(None);
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &small_source(dir.path(), "a", 1), "base", None).unwrap();
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &small_source(dir.path(), "b", 2), "second", None).unwrap();
    assert_eq!(refs(&store), branch_and_tags(&app, &["base", "second"]));
}

/// A store setting that is not the setting of the store is refused with the
/// text of `store create`, and nothing is written.
#[test]
fn test_flow_other_profile_is_refused_and_writes_nothing() {
    let _dog = common::watchdog("test_flow_other_profile_is_refused_and_writes_nothing", LIMIT);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = small_source(dir.path(), "src", 1);
    let app = common::app(None);
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let (list, files) = (refs(&store), snapshot(&store));
    let other = chunk_store::ChunkProfile::new(16 << 10, 64 << 10, 256 << 10).unwrap();
    let err = slicefs_cli::test_flow::create_seed_clone_with(&app, &store, &src, "other", None, Some(other)).unwrap_err().to_string();
    assert!(err.contains("the store exists with other settings: chunk profile"), "{err}");
    assert_eq!(refs(&store), list);
    assert!(snapshot(&store) == files, "the refused call changed the store");
}
