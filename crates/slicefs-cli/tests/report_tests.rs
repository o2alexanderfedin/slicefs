//! `slicefs report <store>` through the binary (RPT-02): a store with
//! distinctive file names, file data, a symlink target, a tag, a branch and a
//! store path, and a check that none of them, nor the home folder, the temp
//! folder, the host name or the user name, is in the output. Nothing here
//! mounts.

pub mod common;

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
    run_report_env(fx, args, &[])
}

/// [`run_report`] with the variables `env` too.
fn run_report_env(fx: &Fixture, args: &[&std::ffi::OsStr], env: &[(&str, &std::ffi::OsStr)]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .env("HOME", &fx.home)
        .env("TMPDIR", &fx.tmpdir)
        .env("SLICEFS_FUSE_TRACE", ENV_VALUE)
        .envs(env.iter().copied())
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

/// One word of the allowlist (review WR-08): 1 or more of
/// `A-Z a-z 0-9 . _ + - =` (a token, a number, or a FUSE option `k=v`).
fn is_word(w: &str) -> bool {
    !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-' | b'='))
}

/// Each line that is not empty is `key: value`, the key is `[a-z0-9_.]+`,
/// and the value is a word or a list of words with `,` (review WR-08: an
/// allowlist of the characters, not a deny-list of known private texts).
fn assert_lines(stdout: &str) {
    for line in stdout.lines().filter(|l| !l.is_empty()) {
        let (key, value) = line.split_once(": ").unwrap_or_else(|| panic!("not a key line: {line:?}"));
        assert!(!key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.'), "bad key in {line:?}");
        assert!(value.split(',').all(is_word), "a value out of the allowlist in {line:?}");
    }
}

/// The output of a report (text or one JSON object) passes the allowlist
/// (review WR-08): [`assert_lines`] or [`assert_json_keys`].
fn assert_allowlisted(stdout: &str) {
    if stdout.trim_start().starts_with('{') {
        let v: serde_json::Value = serde_json::from_str(stdout).unwrap_or_else(|e| panic!("not JSON: {e}\n{stdout}"));
        assert_json_keys(&v, "");
    } else {
        assert_lines(stdout);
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
    assert_allowlisted(&stdout);
    assert_private(&stderr, &canaries);
}

/// The keys of the lines of `stdout`, in their order.
fn keys(stdout: &str) -> Vec<&str> {
    stdout.lines().filter(|l| !l.is_empty()).map(|l| l.split_once(": ").map_or(l, |(k, _)| k)).collect()
}

/// The JSON of `slicefs stats <store> --json --branch BRANCH`.
fn stats_json(fx: &Fixture) -> serde_json::Value {
    let (code, stdout, stderr) = run_report(fx, &["stats".as_ref(), fx.store.as_os_str(), "--json".as_ref(), "--branch".as_ref(), BRANCH.as_ref()]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("stats --json does not parse: {e}\n{stdout}"))
}

/// The key table of the report (PD-01) for a store that opens, has stats and
/// has no mount, on this OS. A test fails when a key is added, removed or
/// renamed: the docs and the `--help` check rely on this list.
#[test]
fn report_keys_are_the_table() {
    let _watchdog = common::watchdog("report_keys_are_the_table", Duration::from_secs(120));
    let fx = private_store();
    let (code, stdout, stderr) = run_report(&fx, &["report".as_ref(), fx.store.as_os_str(), "--branch".as_ref(), BRANCH.as_ref()]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    let mut expected: Vec<&str> = vec!["report", "slicefs.version", "slicefs.commit", "slicefs.target", "slicefs.profile", "slicefs.features"];
    if cfg!(target_os = "macos") {
        expected.extend(["os.name", "os.version", "os.build", "kernel.name", "kernel.release", "kernel.arch"]);
        expected.extend(["fuse.library", "fuse.version", "fuse.backend", "fuse.fskit"]);
    } else {
        expected.extend(["os.name", "os.distro", "os.version", "kernel.name", "kernel.release", "kernel.arch"]);
        expected.extend(["fuse.library", "fuse.version", "fuse.helper"]);
        // The one key that depends on the machine: the helper prints no
        // version, or there is no helper.
        if value(&stdout, "fuse.helper_version").is_some() {
            expected.push("fuse.helper_version");
        }
        expected.push("fuse.device");
    }
    expected.extend(["env.set", "env.other", "config.status"]);
    expected.extend(["store.status", "store.location", "store.format", "store.hash", "store.chunk_min", "store.chunk_avg", "store.chunk_max"]);
    expected.extend(["store.flags.compat", "store.flags.ro_compat", "store.flags.incompat", "store.flags.unknown", "store.access"]);
    expected.extend(["stats.status", "stats.branch", "stats.branch_commit", "stats.logical_bytes", "stats.unique_content_bytes", "stats.cas_bytes", "stats.packs"]);
    expected.extend(["stats.file_dedup_ratio", "stats.overall_ratio", "stats.contents_unique", "stats.contents_shared_2", "stats.contents_shared_3plus", "stats.mounted", "stats.lease_warnings"]);
    expected.extend(["mounts", "mounts.scope"]);
    assert_eq!(keys(&stdout), expected, "{stdout}");
    assert_allowlisted(&stdout);
    assert_eq!(value(&stdout, "store.location"), Some("dir"), "{stdout}");
    assert_eq!(value(&stdout, "store.access"), Some("read-write"), "{stdout}");
    assert_eq!(value(&stdout, "store.flags.unknown"), Some("none"), "{stdout}");
    assert_eq!(value(&stdout, "stats.branch"), Some("named"), "{stdout}");
    assert_eq!(value(&stdout, "stats.branch_commit"), Some("yes"), "{stdout}");
    assert_eq!(value(&stdout, "stats.mounted"), Some("no"), "{stdout}");
    assert_eq!(value(&stdout, "mounts.scope"), Some("locked-only"), "{stdout}");
    // The numbers are those of `slicefs stats` on the same store and branch.
    let stats = stats_json(&fx);
    for (key, field) in [("stats.logical_bytes", "logical_bytes"), ("stats.unique_content_bytes", "unique_content_bytes"), ("stats.cas_bytes", "physical_bytes"), ("stats.packs", "packs")] {
        assert_eq!(Some(number(&stdout, key)), stats[field].as_u64(), "{key} against stats {field}:\n{stdout}\n{stats}");
    }
    let dist = &stats["refcount_distribution"];
    for (key, field) in [("stats.contents_unique", "unique"), ("stats.contents_shared_2", "shared_2x"), ("stats.contents_shared_3plus", "shared_3plus")] {
        assert_eq!(Some(number(&stdout, key)), dist[field].as_u64(), "{key}:\n{stdout}\n{stats}");
    }
    assert_eq!(value(&stdout, "store.format").map(str::to_owned), stats["format"].as_u64().map(|n| n.to_string()), "{stdout}");
}

/// Every key of the objects in `v` matches `^[a-z0-9_]+$` and each string
/// value is one word of the allowlist ([`is_word`]).
fn assert_json_keys(v: &serde_json::Value, path: &str) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                assert!(!k.is_empty() && k.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'), "bad key {k:?} at {path}");
                assert_json_keys(v, &format!("{path}.{k}"));
            }
        }
        serde_json::Value::Array(list) => list.iter().for_each(|v| assert_json_keys(v, path)),
        serde_json::Value::String(s) => assert!(is_word(s), "a value out of the allowlist at {path}: {s:?}"),
        _ => {}
    }
}

/// `slicefs report --json`: one object with the sections of the text form;
/// no key or string value has a `/` or a private text.
#[test]
fn report_json_has_no_private_data() {
    let _watchdog = common::watchdog("report_json_has_no_private_data", Duration::from_secs(120));
    let fx = private_store();
    let args = |json: bool| {
        let mut a: Vec<&std::ffi::OsStr> = vec!["report".as_ref(), fx.store.as_os_str(), "--branch".as_ref(), BRANCH.as_ref()];
        if json {
            a.push("--json".as_ref());
        }
        a
    };
    let (code, stdout, stderr) = run_report(&fx, &args(true));
    println!("{stdout}");
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert_eq!(stdout.lines().count(), 1, "one JSON line:\n{stdout}");
    let v: serde_json::Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("not JSON: {e}\n{stdout}"));
    let obj = v.as_object().expect("one JSON object");
    for section in ["report", "slicefs", "os", "kernel", "fuse", "env", "config", "store", "stats", "mounts", "mounts_scope"] {
        assert!(obj.contains_key(section), "no {section} in:\n{stdout}");
    }
    assert_eq!(v["report"], 1, "{stdout}");
    assert_eq!(v["mounts"], serde_json::json!([]), "{stdout}");
    assert_eq!(v["mounts_scope"], "locked-only", "{stdout}");
    assert_eq!(v["stats"]["mounted"], false, "a yes/no fact is a JSON boolean:\n{stdout}");
    assert!(v["store"]["flags"]["incompat"].is_array(), "a list is a JSON array:\n{stdout}");
    assert_json_keys(&v, "");
    let (_, text, _) = run_report(&fx, &args(false));
    assert_eq!(value(&text, "store.format").map(str::to_owned), v["store"]["format"].as_u64().map(|n| n.to_string()), "{text}\n{stdout}");
    assert_eq!(Some(number(&text, "stats.cas_bytes")), v["stats"]["cas_bytes"].as_u64(), "{text}\n{stdout}");
    let canaries = canaries(&fx);
    assert_private(&stdout, &canaries);
    assert_allowlisted(&stdout);
    assert_private(&stderr, &canaries);
}

/// `args` with `--json` at the end when `json` is set.
fn with_json<'a>(args: &[&'a std::ffi::OsStr], json: bool) -> Vec<&'a std::ffi::OsStr> {
    let mut a = args.to_vec();
    if json {
        a.push("--json".as_ref());
    }
    a
}

/// The value of `key` (`section.field` or `section.flags.field`) in the
/// text, or in the JSON object of `stdout` with `--json` (a string, a
/// number, or `none` for an empty list).
fn fact(stdout: &str, key: &str, json: bool) -> Option<String> {
    if !json {
        return value(stdout, key).map(str::to_owned);
    }
    let v: serde_json::Value = serde_json::from_str(stdout).unwrap_or_else(|e| panic!("not JSON: {e}\n{stdout}"));
    let mut at = &v;
    for part in key.split('.') {
        at = at.get(part)?;
    }
    match at {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(list) if list.is_empty() => Some("none".to_owned()),
        serde_json::Value::Array(list) => Some(list.iter().map(|w| w.as_str().unwrap_or("?").to_owned()).collect::<Vec<_>>().join(",")),
        other => Some(other.to_string()),
    }
}

/// The failure paths (PD-02, PD-08): a path that is not a store, a store
/// that this build refuses, a store with `--local-dir` and `--config`, and an
/// `s3://` path that the start check refuses. In text and in JSON, stdout
/// and stderr have no private text.
#[test]
fn report_failure_paths_have_no_private_data() {
    let _watchdog = common::watchdog("report_failure_paths_have_no_private_data", Duration::from_secs(180));
    let fx = private_store();
    let mut canaries = canaries(&fx);
    let notastore = fx.tmp.path().join("notastore-canary-R7G2");
    std::fs::create_dir_all(&notastore).unwrap();
    let refused = fx.tmp.path().join("refused-canary-U3M5");
    let localdir = fx.tmp.path().join("localdir-canary-D8S4");
    let config = fx.tmp.path().join("config-canary-C2Z5.toml");
    std::fs::write(&config, "pools = true\n").unwrap();
    // The name of the unknown flag is not a canary: the report prints it on purpose.
    let (code, stdout, stderr) = run_report(&fx, &["store".as_ref(), "create".as_ref(), refused.as_os_str(), "--format-line".as_ref(), "incompat future-canaryflag r-test".as_ref()]);
    assert_eq!(code, 0, "store create:\n{stdout}\n{stderr}");
    for p in [&notastore, &refused, &localdir, &config] {
        canaries.extend(path_forms(p));
    }
    canaries.extend(["notastore-canary-R7G2", "refused-canary-U3M5", "localdir-canary-D8S4", "config-canary-C2Z5", "bucket-canary-B6Y1", "prefix-canary-E2U9"].map(str::to_owned));

    // A path that does not exist and a regular file (a typo of the user):
    // exit 1, and the path is in neither stdout nor stderr.
    let nopath = fx.tmp.path().join("nopath-canary-Y4K1").join("x");
    let afile = fx.tmp.path().join("afile-canary-G7P3");
    std::fs::write(&afile, b"x").unwrap();
    canaries.extend(["nopath-canary-Y4K1", "afile-canary-G7P3"].map(str::to_owned));
    canaries.extend(path_forms(&afile));
    for json in [false, true] {
        for p in [&nopath, &afile] {
            let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), p.as_os_str()], json));
            assert_eq!(code, 1, "json={json} {p:?}\nstdout:\n{stdout}\nstderr:\n{stderr}");
            assert_eq!(fact(&stdout, "store.status", json).as_deref(), Some("no-store"), "{stdout}");
            assert_private(&stdout, &canaries);
            assert_allowlisted(&stdout);
            assert_private(&stderr, &canaries);
        }
    }

    for json in [false, true] {
        // A folder that is not a store: the other parts print, then exit 1.
        let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), notastore.as_os_str()], json));
        assert_eq!(code, 1, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert_eq!(fact(&stdout, "store.status", json).as_deref(), Some("no-store"), "{stdout}");
        assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("skipped"), "{stdout}");
        assert!(fact(&stdout, "kernel.release", json).is_some(), "{stdout}");
        if json {
            let e: serde_json::Value = serde_json::from_str(stderr.trim()).unwrap_or_else(|e| panic!("stderr is not one JSON object: {e}\n{stderr}"));
            assert!(e.get("error").is_some(), "{stderr}");
            let out: serde_json::Value = serde_json::from_str(&stdout).unwrap();
            assert_eq!(out["mounts"], serde_json::json!([]), "{stdout}");
            assert_eq!(out["mounts_scope"], "locked-only", "{stdout}");
        } else {
            assert_eq!(stderr, "slicefs report error: no SliceFS store at the given path\n");
            assert_eq!(value(&stdout, "mounts"), Some("0"), "{stdout}");
            assert_eq!(value(&stdout, "mounts.scope"), Some("locked-only"), "{stdout}");
        }
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
        assert_private(&stderr, &canaries);

        // A store with an unknown incompat flag: refused, but its format
        // and flags show; no stats.
        let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), refused.as_os_str()], json));
        assert_eq!(code, 0, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert_eq!(fact(&stdout, "store.access", json).as_deref(), Some("refused"), "{stdout}");
        assert_eq!(fact(&stdout, "store.refused", json).as_deref(), Some("incompat-flag"), "{stdout}");
        assert_eq!(fact(&stdout, "store.flags.unknown", json).as_deref(), Some("future-canaryflag"), "{stdout}");
        assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("skipped"), "{stdout}");
        assert!(fact(&stdout, "store.format", json).is_some_and(|f| f.parse::<u32>().is_ok()), "{stdout}");
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
        assert_private(&stderr, &canaries);

        // The fixture with --local-dir and --config: neither path shows.
        let args = ["report".as_ref(), fx.store.as_os_str(), "--branch".as_ref(), BRANCH.as_ref(), "--local-dir".as_ref(), localdir.as_os_str(), "--config".as_ref(), config.as_os_str()];
        let (code, stdout, stderr) = run_report(&fx, &with_json(&args, json));
        assert_eq!(code, 0, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("ok"), "{stdout}");
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
        assert_private(&stderr, &canaries);

        // An s3:// path with no --local-dir: the shared start check of every
        // command refuses it (with or without the s3 feature) before the
        // report runs; its text names neither the bucket nor the prefix.
        let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), "s3://bucket-canary-B6Y1/prefix-canary-E2U9".as_ref()], json));
        assert_eq!(code, 1, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(!stderr.is_empty());
        assert_private(&stderr, &canaries);
    }
}

/// Review WR-01: a bad `SLICEFS_*` value, a `--config` file that is not
/// TOML or has a bad value, and a `--config` file that is not there do not
/// stop the report. It prints every part with `config.status: invalid` or
/// `unreadable`, exits 0, and shows neither the value nor the path, in text
/// and in JSON. The valid `--branch` still applies.
#[test]
fn report_with_a_bad_config_prints_a_word_and_no_value_or_path() {
    let _watchdog = common::watchdog("report_with_a_bad_config_prints_a_word_and_no_value_or_path", Duration::from_secs(180));
    let fx = private_store();
    let mut canaries = canaries(&fx);
    let notoml = fx.tmp.path().join("config-canary-C2Z5.toml");
    std::fs::write(&notoml, "pools = [\n").unwrap();
    let badvalue = fx.tmp.path().join("config-canary-V8K2.toml");
    std::fs::write(&badvalue, "pools = \"fileval-canary-F4J9\"\n").unwrap();
    let missing = fx.tmp.path().join("config-canary-M3X6.toml");
    for p in [&notoml, &badvalue, &missing] {
        canaries.extend(path_forms(p));
    }
    canaries.extend(["config-canary-", "envvalue-canary-P5L2", "fileval-canary-F4J9"].map(str::to_owned));
    let store = |extra: &[&'static str]| -> Vec<std::ffi::OsString> {
        let mut a: Vec<std::ffi::OsString> = vec!["report".into(), fx.store.clone().into_os_string(), "--branch".into(), BRANCH.into()];
        a.extend(extra.iter().map(std::ffi::OsString::from));
        a
    };
    let config = |p: &Path| -> Vec<std::ffi::OsString> {
        let mut a = store(&[]);
        a.extend(["--config".into(), p.as_os_str().to_owned()]);
        a
    };
    // The arguments, the variables, and the word of `config.status`.
    type Case<'a> = (Vec<std::ffi::OsString>, Vec<(&'a str, &'a std::ffi::OsStr)>, &'a str);
    let cases: Vec<Case<'_>> = vec![
        (store(&[]), vec![("SLICEFS_POOLS", "envvalue-canary-P5L2".as_ref())], "invalid"),
        (config(&badvalue), vec![], "invalid"),
        (config(&notoml), vec![], "unreadable"),
        (config(&missing), vec![], "unreadable"),
    ];
    for (args, env, want) in &cases {
        for json in [false, true] {
            let args: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_os_str()).collect();
            let (code, stdout, stderr) = run_report_env(&fx, &with_json(&args, json), env);
            assert_eq!(code, 0, "json={json} {want}\nstdout:\n{stdout}\nstderr:\n{stderr}");
            assert_eq!(fact(&stdout, "config.status", json).as_deref(), Some(*want), "{stdout}");
            assert_eq!(fact(&stdout, "store.status", json).as_deref(), Some("ok"), "{stdout}");
            assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("ok"), "{stdout}");
            assert_eq!(fact(&stdout, "stats.branch", json).as_deref(), Some("named"), "the valid --branch applies:\n{stdout}");
            assert!(stderr.is_empty(), "{stderr}");
            assert_private(&stdout, &canaries);
            assert_allowlisted(&stdout);
        }
    }
    // The other commands keep the strict load: the error names the value.
    let (code, _, stderr) = run_report_env(&fx, &["stats".as_ref(), fx.store.as_os_str()], &[("SLICEFS_POOLS", "envvalue-canary-P5L2".as_ref())]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("envvalue-canary-P5L2"), "{stderr}");
}

/// Review WR-04: a store path that cannot be checked (here a symlink loop,
/// which fails for root too) is not "no store": the report prints
/// `store.status: unreadable` with the location, skips the stats, exits 0,
/// and shows no path or error text.
#[test]
fn report_on_a_path_that_cannot_be_checked_is_unreadable_not_no_store() {
    let _watchdog = common::watchdog("report_on_a_path_that_cannot_be_checked_is_unreadable_not_no_store", Duration::from_secs(120));
    let fx = private_store();
    let looped = fx.tmp.path().join("loop-canary-S6D1");
    std::os::unix::fs::symlink("loop-canary-S6D1", &looped).unwrap();
    let mut canaries = canaries(&fx);
    canaries.push("loop-canary-S6D1".to_owned());
    for json in [false, true] {
        let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), looped.as_os_str()], json));
        assert_eq!(code, 0, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert_eq!(fact(&stdout, "store.status", json).as_deref(), Some("unreadable"), "{stdout}");
        assert_eq!(fact(&stdout, "store.location", json).as_deref(), Some("dir"), "{stdout}");
        assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("skipped"), "{stdout}");
        assert!(stderr.is_empty(), "{stderr}");
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
    }
}

/// Review WR-08: a report on a real store with no `--branch` (the stats walk
/// then reads the branch of this host, whose name is the host name) shows
/// neither the host name nor the branch name, has nothing on stderr (no
/// lease line), and passes the allowlist, in text and in JSON.
#[test]
fn report_with_no_branch_has_no_host_name_and_no_stderr() {
    let _watchdog = common::watchdog("report_with_no_branch_has_no_host_name_and_no_stderr", Duration::from_secs(120));
    let fx = private_store();
    let canaries = canaries(&fx);
    for json in [false, true] {
        let (code, stdout, stderr) = run_report(&fx, &with_json(&["report".as_ref(), fx.store.as_os_str()], json));
        assert_eq!(code, 0, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        assert_eq!(fact(&stdout, "stats.status", json).as_deref(), Some("ok"), "{stdout}");
        assert_eq!(fact(&stdout, "stats.branch", json).as_deref(), Some("host"), "{stdout}");
        assert_eq!(fact(&stdout, "stats.lease_warnings", json).as_deref(), Some("0"), "{stdout}");
        assert!(stderr.is_empty(), "nothing on stderr, no lease line: {stderr}");
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
    }
}

/// The names of the mount record files (`mount-*.json`) in `ctl/` of `store`.
fn record_files(store: &Path) -> Vec<String> {
    std::fs::read_dir(store.join("ctl"))
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("mount-") && n.ends_with(".json")).collect())
        .unwrap_or_default()
}

/// PD-05: a running mount (in this process, through `start`) writes its
/// record; the report lists it with its options and no private text; the
/// stop removes the record, and the report then has no mount.
#[test]
fn report_lists_a_running_mount_without_private_data() {
    let _watchdog = common::watchdog("report_lists_a_running_mount_without_private_data", Duration::from_secs(180));
    let fx = private_store();
    let canaries = canaries(&fx);
    let app = common::builder(slicefs::Config::builder().branch(BRANCH).build().unwrap()).build().unwrap();
    let args = slicefs_cli::mount::StartArgs { branch: Some(BRANCH.to_owned()), ..Default::default() };
    let mut started = slicefs_cli::mount::start(&app, &fx.store, &args, None).unwrap_or_else(|e| panic!("start: {e}"));
    assert_eq!(record_files(&fx.store).len(), 1, "one record while the mount runs");
    // What run_mount adds after the start: the workers, and on macOS the
    // FUSE-T version (review WR-08: on Linux run_mount gives none).
    let macos = cfg!(target_os = "macos");
    started.record_run_facts(3, true, macos.then_some((1, 2, 9))).unwrap();
    assert_eq!(record_files(&fx.store).len(), 1, "the rewrite keeps one record");
    let report = ["report".as_ref(), fx.store.as_os_str(), "--branch".as_ref(), BRANCH.as_ref()];
    for json in [false, true] {
        let (code, stdout, stderr) = run_report(&fx, &with_json(&report, json));
        println!("{stdout}");
        assert_eq!(code, 0, "json={json}\nstdout:\n{stdout}\nstderr:\n{stderr}");
        if json {
            let v: serde_json::Value = serde_json::from_str(&stdout).unwrap();
            let m = &v["mounts"][0];
            assert_eq!(v["mounts"].as_array().map(Vec::len), Some(1), "{stdout}");
            assert_eq!(m["recorded"], "yes", "{stdout}");
            assert_eq!(m["access"], "read-write", "{stdout}");
            assert_eq!(m["role"], "first", "{stdout}");
            assert!(m["fuse_options"].as_array().is_some_and(|o| o.iter().any(|w| w == "fsname=slicefs")), "{stdout}");
            assert_eq!(v["stats"]["mounted"], true, "{stdout}");
            assert_json_keys(&v, "");
        } else {
            assert_eq!(value(&stdout, "mounts"), Some("1"), "{stdout}");
            assert_eq!(value(&stdout, "mounts.scope"), Some("locked-only"), "{stdout}");
            assert_eq!(value(&stdout, "mount.1.recorded"), Some("yes"), "{stdout}");
            assert_eq!(value(&stdout, "mount.1.access"), Some("read-write"), "{stdout}");
            assert!(value(&stdout, "mount.1.fuse_options").is_some_and(|o| o.split(',').any(|w| w == "fsname=slicefs")), "{stdout}");
            assert_eq!(value(&stdout, "stats.mounted"), Some("yes"), "{stdout}");
            for (key, want) in [("mount.1.role", "first"), ("mount.1.ref_kind", "branch"), ("mount.1.workers", "3"), ("mount.1.workers_from", "set"), ("mount.1.branch", "given"), ("mount.1.local_dir", "default")] {
                assert_eq!(value(&stdout, key), Some(want), "{key}:\n{stdout}");
            }
            for (key, want) in [("mount.1.backend", "fskit"), ("mount.1.fuse_t_version", "1.2.9")] {
                assert_eq!(value(&stdout, key), macos.then_some(want), "{key}: only a macOS mount has it:\n{stdout}");
            }
            assert_lines(&stdout);
        }
        assert_private(&stdout, &canaries);
        assert_allowlisted(&stdout);
        assert_private(&stderr, &canaries);
    }
    started.stop();
    assert_eq!(record_files(&fx.store), Vec::<String>::new(), "the stop removes the record");
    let (code, stdout, stderr) = run_report(&fx, &report);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert_eq!(value(&stdout, "mounts"), Some("0"), "{stdout}");
    assert_private(&stdout, &canaries);
    assert_allowlisted(&stdout);
}
