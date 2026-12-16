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
