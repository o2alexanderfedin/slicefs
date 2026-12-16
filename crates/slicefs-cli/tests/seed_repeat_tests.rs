//! A repeat of `slicefs seed STORE SRC --name N` through the binary (#623,
//! CLI-04): when the tag N exists, the seed computes the tree of SRC in a
//! hash-only pass and writes nothing to the store. `seed` needs `--name`
//! (CLI-01). Nothing here mounts.

mod common;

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
