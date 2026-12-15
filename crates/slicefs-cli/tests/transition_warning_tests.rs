//! The transition warnings of `seed` and `import` through the binary (#622,
//! #623): each warning in its case only, at most once in a run, and none in
//! the new flow (`store create`, then `--name`). The stdout and the exit code
//! stay as before. Nothing here mounts.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const BRANCH: &str = "transition-test";

/// The start of each warning line.
const NEW_STORE: &str = "made a new store; a later release will refuse this: run \"slicefs store create ";
const SEED_NO_NAME: &str = "warning: slicefs seed without --name is deprecated; a later release will require --name: use \"slicefs seed --name NAME STORE SOURCE_DIR\"";
const IMPORT_NO_NAME: &str = "warning: slicefs import without --name is deprecated; a later release will require --name: use \"slicefs import --name NAME STORE INPUT\"";
const HOST_BRANCH: &str = "warning: slicefs seed without --name makes the branch transition-test in a store with no branch and no tag; a later release will make a tag instead: use \"slicefs seed --name NAME STORE SOURCE_DIR\", and make a branch with \"slicefs root create\" or \"slicefs root clone STORE NAME\"";

fn slicefs(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(["--branch", BRANCH]).args(args).stdin(std::process::Stdio::null()).output().expect("run slicefs")
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The `warning:` lines of a run.
fn warnings(out: &Output) -> Vec<String> {
    text(&out.stderr).lines().filter(|l| l.starts_with("warning:")).map(str::to_owned).collect()
}

/// The new-store line of the command `cmd` on `store`.
fn new_store(cmd: &str, store: &Path) -> String {
    format!("warning: slicefs {cmd} {NEW_STORE}{}\" first", store.display())
}

/// A source directory `dir/name` with one file of `content`.
fn source(dir: &Path, name: &str, content: &[u8]) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.txt"), content).unwrap();
    root
}

/// The tar of `src` in `dir/name.tar` (system tar).
fn tar_of(src: &Path, dir: &Path, name: &str) -> PathBuf {
    let file = dir.join(format!("{name}.tar"));
    let run = Command::new("tar").env("COPYFILE_DISABLE", "1").arg("-cf").arg(&file).arg("-C").arg(src).arg(".").output().unwrap();
    assert!(run.status.success(), "tar -cf: {}", text(&run.stderr));
    file
}

/// A run with exit code 0, and its stdout.
fn ok(out: &Output) -> String {
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    text(&out.stdout)
}

/// The stdout of a new tag, as before: the ID (a UUID with hyphens), then
/// the name if the tag has one.
fn assert_tag_line(stdout: &str, name: Option<&str>) -> String {
    let line = stdout.strip_suffix('\n').unwrap_or_else(|| panic!("one line: {stdout:?}"));
    assert!(!line.contains('\n'), "one line: {stdout:?}");
    let (id, rest) = line.split_once(' ').map_or((line, None), |(a, b)| (a, Some(b)));
    assert_eq!(id.len(), 36, "a UUID: {line:?}");
    assert!(id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'), "a UUID: {line:?}");
    assert_eq!(rest, name, "{line:?}");
    id.to_owned()
}

/// The old form: `seed` with no store and no `--name`. It makes the store
/// and the branch of this host, as before (no stdout, exit 0), and warns
/// about the store and the branch, once each. The branch line also tells
/// to give `--name`, so the no-name line is not written too.
#[test]
fn seed_with_no_store_and_no_name() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = source(dir.path(), "src", b"a");
    let out = slicefs(&["seed", s(&store), s(&src)]);
    assert_eq!(ok(&out), "", "a seed on the branch prints nothing");
    assert_eq!(warnings(&out), [new_store("seed", &store), HOST_BRANCH.to_owned()]);
    let list = ok(&slicefs(&["root", "list", s(&store), "--kind", "branch"]));
    assert!(list.contains(BRANCH), "the branch is made as before: {list}");
}

/// `seed --name` with no store: only the store line; it prints the tag.
#[test]
fn seed_with_no_store_and_a_name() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = source(dir.path(), "src", b"a");
    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v1"]);
    assert_tag_line(&ok(&out), Some("v1"));
    assert_eq!(warnings(&out), [new_store("seed", &store)]);
}

/// The new flow: `store create`, then `seed --name` and `import --name`.
/// No warning; a repeat of the same name and tree is a success, and another
/// name of the same tree adds that tag (#621).
#[test]
fn the_new_flow_warns_nothing() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = source(dir.path(), "src", b"a");
    let tar = tar_of(&source(dir.path(), "t", b"t"), dir.path(), "t");
    for out in [slicefs(&["store", "create", s(&store)]), slicefs(&["store", "create", s(&store)])] {
        ok(&out);
        assert_eq!(warnings(&out), Vec::<String>::new());
    }
    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v1"]);
    let v1 = assert_tag_line(&ok(&out), Some("v1"));
    assert_eq!(warnings(&out), Vec::<String>::new(), "{}", text(&out.stderr));

    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v1"]);
    assert_eq!(assert_tag_line(&ok(&out), Some("v1")), v1, "the same tag");
    assert!(text(&out.stderr).contains("note: the tag v1 exists with the same tree; nothing was made"), "{}", text(&out.stderr));
    assert_eq!(warnings(&out), Vec::<String>::new());

    let out = slicefs(&["seed", s(&store), s(&src), "--name", "v2"]);
    assert_ne!(assert_tag_line(&ok(&out), Some("v2")), v1, "another name of the same tree is a new tag");
    assert_eq!(warnings(&out), Vec::<String>::new());

    let out = slicefs(&["import", s(&store), s(&tar), "--name", "t1"]);
    assert_tag_line(&ok(&out), Some("t1"));
    assert_eq!(warnings(&out), Vec::<String>::new());
}

/// `store create`, then `seed` with no `--name`: the branch of this host, as
/// before, and only the branch line.
#[test]
fn seed_with_no_name_into_a_new_store() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let src = source(dir.path(), "src", b"a");
    ok(&slicefs(&["store", "create", s(&store)]));
    let out = slicefs(&["seed", s(&store), s(&src)]);
    assert_eq!(ok(&out), "");
    assert_eq!(warnings(&out), [HOST_BRANCH]);
}

/// `seed` with no `--name` into a store with data: the no-name line only. A
/// repeat of the same tree makes nothing (#621) and prints the root that is
/// there, with the same line.
#[test]
fn seed_with_no_name_into_a_store_with_data() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    ok(&slicefs(&["store", "create", s(&store)]));
    ok(&slicefs(&["seed", s(&store), s(&source(dir.path(), "first", b"a")), "--name", "v1"]));
    let src = source(dir.path(), "src", b"b");

    let out = slicefs(&["seed", s(&store), s(&src)]);
    let id = assert_tag_line(&ok(&out), None);
    assert_eq!(warnings(&out), [SEED_NO_NAME]);

    let out = slicefs(&["seed", s(&store), s(&src)]);
    assert_eq!(assert_tag_line(&ok(&out), None), id, "the repeat makes nothing");
    assert!(text(&out.stderr).contains("exists with the same tree; nothing was made"), "{}", text(&out.stderr));
    assert_eq!(warnings(&out), [SEED_NO_NAME]);
}

/// `import` with no store and no `--name`: the store line and the no-name
/// line. Without `--name`, each import makes a new tag, as before.
#[test]
fn import_with_no_store_and_no_name() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let tar = tar_of(&source(dir.path(), "t", b"t"), dir.path(), "t");
    let out = slicefs(&["import", s(&store), s(&tar)]);
    let first = assert_tag_line(&ok(&out), None);
    assert_eq!(warnings(&out), [new_store("import", &store), IMPORT_NO_NAME.to_owned()]);

    let out = slicefs(&["import", s(&store), s(&tar)]);
    assert_ne!(assert_tag_line(&ok(&out), None), first, "a new tag for the same tree");
    assert_eq!(warnings(&out), [IMPORT_NO_NAME]);
}

/// `import --name` with no store: the store line only.
#[test]
fn import_with_no_store_and_a_name() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let tar = tar_of(&source(dir.path(), "t", b"t"), dir.path(), "t");
    let out = slicefs(&["import", s(&store), s(&tar), "--name", "t1"]);
    assert_tag_line(&ok(&out), Some("t1"));
    assert_eq!(warnings(&out), [new_store("import", &store)]);
}

/// A refusal before the store checks writes no warning; a failure after the
/// warning keeps exit 1, and with `--json` the error object is still the
/// last line of stderr.
#[test]
fn failures_keep_their_exit_and_error_line() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let out = slicefs(&["seed", s(&store), s(&dir.path().join("no-such-source"))]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(warnings(&out), Vec::<String>::new(), "a bad source is refused first");
    assert!(!store.exists(), "and makes no store");

    ok(&slicefs(&["store", "create", s(&store)]));
    let bad = dir.path().join("bad.tar");
    std::fs::write(&bad, vec![0x5a; 1024]).unwrap();
    let out = slicefs(&["import", s(&store), s(&bad)]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
    assert_eq!(warnings(&out), [IMPORT_NO_NAME]);
    assert!(text(&out.stderr).lines().last().unwrap().starts_with("slicefs import error: "), "{}", text(&out.stderr));

    let out = slicefs(&["--json", "import", s(&store), s(&bad)]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(warnings(&out), [IMPORT_NO_NAME]);
    let err = text(&out.stderr);
    let v: serde_json::Value = serde_json::from_str(err.lines().last().unwrap()).unwrap_or_else(|e| panic!("{err:?}: {e}"));
    assert!(v["error"].as_str().is_some_and(|m| !m.is_empty()), "{v}");
}
