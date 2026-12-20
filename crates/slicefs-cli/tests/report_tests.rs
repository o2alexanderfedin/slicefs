//! `slicefs report <store>` through the binary (RPT-02): a store with
//! distinctive file names, file data, a symlink target, a tag, a branch and a
//! store path, and a check that none of them, nor the home folder, the temp
//! folder, the host name or the user name, is in the output. Nothing here
//! mounts.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use tempfile::TempDir;

/// The branch of the fixture store.
const BRANCH: &str = "branch-canary-N8C4";
/// The tag of the seed.
const TAG: &str = "tag-canary-J2V7";
/// The value of `SLICEFS_FUSE_TRACE` in the run: the report may name the
/// variable, never its value.
const ENV_VALUE: &str = "envvalue-canary-V3C6";

/// The names and data markers of the source tree.
const TREE_CANARIES: [&str; 9] = [
    "src-canary-L4K9",
    "secret-name-M4R8.txt",
    "secret-data-Z6W1",
    "private-dir-H5T3",
    "inner-name-Q2D7.dat",
    "inner-data-R7K3",
    "link-canary-X1B5",
    "target-canary-W6N3",
    "rpt-canary-",
];

/// The fixture: a store with private names, data and paths, under one temp
/// folder.
struct Fixture {
    tmp: TempDir,
    store: PathBuf,
    home: PathBuf,
    tmpdir: PathBuf,
}

/// Makes the fixture store: the source tree with the canary names and data,
/// seeded with the tag [`TAG`] and the branch [`BRANCH`] at
/// `<tmp>/user-path-K7Q2/store-canary-P9F1`.
fn private_store() -> Fixture {
    let tmp = tempfile::Builder::new().prefix("rpt-canary-").tempdir().unwrap();
    let home = tmp.path().join("home-canary-H3Q8");
    let tmpdir = tmp.path().join("tmpdir-canary-T5V2");
    let src = tmp.path().join("src-canary-L4K9");
    for dir in [&home, &tmpdir, &src.join("private-dir-H5T3")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(src.join("secret-name-M4R8.txt"), "secret-data-Z6W1\n".repeat(20 * 1024 / 17)).unwrap();
    std::fs::write(src.join("private-dir-H5T3").join("inner-name-Q2D7.dat"), "inner-data-R7K3\n".repeat(64)).unwrap();
    std::os::unix::fs::symlink("target-canary-W6N3", src.join("link-canary-X1B5")).unwrap();
    let store = tmp.path().join("user-path-K7Q2").join("store-canary-P9F1");
    std::fs::create_dir_all(store.parent().unwrap()).unwrap();
    let config = slicefs::Config::builder().branch(BRANCH).build().unwrap();
    let app = common::builder(config).build().unwrap();
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, TAG, None).unwrap();
    Fixture { tmp, store, home, tmpdir }
}

/// The exit code, stdout and stderr of `slicefs ARGS`, with `HOME` and
/// `TMPDIR` in the fixture and a canary value in `SLICEFS_FUSE_TRACE`.
fn run_report(fx: &Fixture, args: &[&std::ffi::OsStr]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .env("HOME", &fx.home)
        .env("TMPDIR", &fx.tmpdir)
        .env("SLICEFS_FUSE_TRACE", ENV_VALUE)
        .stdin(Stdio::null())
        .output()
        .expect("run slicefs");
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code().unwrap_or(-1), text(&out.stdout), text(&out.stderr))
}

/// The text of a path, and of its canonical form when that differs.
fn path_forms(p: &Path) -> Vec<String> {
    let mut forms = vec![p.to_string_lossy().into_owned()];
    if let Ok(c) = std::fs::canonicalize(p) {
        forms.push(c.to_string_lossy().into_owned());
    }
    forms
}

/// The host name from `uname -n` (a tool, not a libc call).
fn host_name() -> Option<String> {
    let out = Command::new("uname").arg("-n").stdin(Stdio::null()).output().ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// Every text that must not be in the output of the report on `fx`.
fn canaries(fx: &Fixture) -> Vec<String> {
    let mut c: Vec<String> = TREE_CANARIES.iter().map(|s| s.to_string()).collect();
    c.extend(
        [BRANCH, TAG, ENV_VALUE, "home-canary-H3Q8", "tmpdir-canary-T5V2", "user-path-K7Q2", "store-canary-P9F1"]
            .iter()
            .map(|s| s.to_string()),
    );
    c.extend(path_forms(&fx.store));
    c.extend(path_forms(fx.tmp.path()));
    c.extend(path_forms(&std::env::temp_dir()));
    if let Ok(home) = std::env::var("HOME")
        && home.len() > 1
    {
        c.push(home);
    }
    if let Some(host) = host_name()
        && host.len() >= 4
    {
        if let Ok(branch) = slicefs_cli::host::branch_of(&host) {
            c.push(branch);
        }
        c.push(host);
    }
    for var in ["USER", "LOGNAME"] {
        if let Ok(user) = std::env::var(var)
            && user.len() >= 3
            && user != "root"
        {
            c.push(user);
        }
    }
    c
}

/// No canary is a part of `out`.
fn assert_private(out: &str, canaries: &[String]) {
    for c in canaries {
        assert!(!out.contains(c.as_str()), "the output has the private text {c:?}:\n{out}");
    }
}

/// Each line that is not empty is `key: value`, the key is `[a-z0-9_.]+`, and
/// the value has no `/`.
fn assert_lines(stdout: &str) {
    for line in stdout.lines().filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once(": ").unwrap_or_else(|| panic!("not a key line: {line:?}"));
        assert!(!key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.'), "bad key in {line:?}");
        assert!(!value.contains('/'), "a value with a / in {line:?}");
    }
}

/// The value of the line `key: value` of `stdout`.
fn value<'a>(stdout: &'a str, key: &str) -> Option<&'a str> {
    stdout.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
}

/// A number of the line `key`.
fn number(stdout: &str, key: &str) -> u64 {
    value(stdout, key).unwrap_or_else(|| panic!("no {key} line:\n{stdout}")).parse().unwrap_or_else(|_| panic!("{key} is not a number:\n{stdout}"))
}

#[test]
fn report_has_no_private_data() {
    let _watchdog = common::watchdog("report_has_no_private_data", Duration::from_secs(120));
    let fx = private_store();
    let (code, stdout, stderr) = run_report(&fx, &["report".as_ref(), fx.store.as_os_str(), "--branch".as_ref(), BRANCH.as_ref()]);
    // The output of the report, for a by-hand run with --nocapture (it has no
    // private data, which this test checks).
    println!("{stdout}");
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert_eq!(stdout.lines().next(), Some("report: 1"), "{stdout}");
    let commit = value(&stdout, "slicefs.commit").unwrap_or_else(|| panic!("no slicefs.commit line:\n{stdout}"));
    assert!(commit == "unknown" || ((7..=40).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))), "{stdout}");
    assert!(value(&stdout, "slicefs.target").is_some_and(|t| !t.is_empty()), "{stdout}");
    for key in ["os.name", "kernel.release", "fuse.library", "env.set"] {
        assert!(value(&stdout, key).is_some(), "no {key} line:\n{stdout}");
    }
    assert!(value(&stdout, "env.set").is_some_and(|v| v.split(',').any(|n| n == "SLICEFS_FUSE_TRACE")), "{stdout}");
    assert_eq!(value(&stdout, "store.status"), Some("ok"), "{stdout}");
    number(&stdout, "store.format");
    assert!(number(&stdout, "stats.logical_bytes") > 0, "{stdout}");
    assert_eq!(value(&stdout, "mounts"), Some("0"), "{stdout}");
    let canaries = canaries(&fx);
    assert_lines(&stdout);
    assert_private(&stdout, &canaries);
    assert_private(&stderr, &canaries);
}
