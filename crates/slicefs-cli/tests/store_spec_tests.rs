//! The store argument of every command (plan 41-25): a directory or
//! `s3://BUCKET/PREFIX`. The refusals come before the command makes a file, a
//! folder or a network call; they run the `slicefs` binary in an empty folder
//! and look at that folder after. Nothing here needs a server or a mount.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use slicefs_cli::filesystem::{StoreSpace, S3_SPACE_BYTES};
use slicefs_cli::store_spec::StoreSpec;
use tempfile::TempDir;

/// The store of the tests: no server answers, and none is asked.
const S3: &str = "s3://bucket/some/prefix";

/// Runs `slicefs` with `args` in `cwd`, with a fake login in the environment
/// and no way to reach the metadata service of a cloud. It is stopped after
/// 60 s (by its PID) when it does not end.
fn slicefs(cwd: &Path, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(args)
        .current_dir(cwd)
        // R8: the run folder of a store at a URL, never the state folder of
        // the user.
        .env("SLICEFS_RUN_DIR", cwd.join("run-dir"))
        .env("AWS_ACCESS_KEY_ID", "AKIAFAKEACCESSKEY0000")
        .env("AWS_SECRET_ACCESS_KEY", "fakesecretvalue/never/in/a/message")
        .env("AWS_REGION", "us-east-1")
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run slicefs");
    let start = Instant::now();
    loop {
        if child.try_wait().expect("wait").is_some() {
            break;
        }
        if start.elapsed() > Duration::from_secs(60) {
            child.kill().expect("stop the child by its PID");
            break;
        }
        // real time: event poll: the end of the slicefs child process
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().expect("output")
}

/// Every command with the S3 store `store` in each place that takes a store.
fn commands(store: &str, dir: &Path) -> Vec<Vec<String>> {
    let (mp, src, other) = (dir.join("mp"), dir.join("src"), dir.join("other-store"));
    let (mp, src, other) = (mp.to_str().unwrap().to_string(), src.to_str().unwrap().to_string(), other.to_str().unwrap().to_string());
    let hash = "00".repeat(33);
    let each: Vec<Vec<&str>> = vec![
        vec!["mount", &mp, "--store", store],
        vec!["unmount", &mp, "--store", store],
        vec!["seed", "--name", "x", store, &src],
        vec!["gc", store],
        vec!["rehash", store, &other],
        vec!["rehash", &other, store],
        vec!["rehash", "--dry-run", store],
        vec!["stats", store],
        vec!["scrub", store],
        vec!["root", "list", store],
        vec!["root", "create", store],
        vec!["root", "clone", store, "x"],
        vec!["root", "keep", store, "x"],
        vec!["root", "delete", store, "x"],
        vec!["root", "log", store, "x"],
        vec!["root", "commit", store],
        vec!["root", "set", store, "x", "k", "v"],
        vec!["root", "unset", store, "x", "k"],
        vec!["pin", "add", store, &hash],
        vec!["pin", "list", store],
        vec!["pin", "rm", store, "x"],
    ];
    each.into_iter().map(|c| c.into_iter().map(String::from).collect()).collect()
}

/// Runs each command of [`commands`] (plain, then `--json`) with `extra`
/// options before it; checks that it fails with exit 1 and `text` on stderr,
/// and that it made nothing in its folder.
fn every_command_refuses(store: &str, extra: &[&str], text: &str) {
    let dir = TempDir::new().unwrap();
    let cwd = TempDir::new().unwrap();
    for json in [false, true] {
        for cmd in commands(store, dir.path()) {
            let mut args: Vec<&str> = extra.to_vec();
            if json {
                args.push("--json");
            }
            args.extend(cmd.iter().map(String::as_str));
            let out = slicefs(cwd.path(), &args);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
            assert!(err.contains(text), "{args:?}: {err:?} has no {text:?}");
            assert!(!err.contains("AKIAFAKE") && !err.contains("fakesecretvalue"), "{args:?}: a key in {err:?}");
        }
    }
    assert_eq!(std::fs::read_dir(cwd.path()).unwrap().count(), 0, "a refused command made a file or a folder");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "a refused command made a file or a folder");
}

#[test]
fn parse_gives_dir_or_s3() {
    assert_eq!(StoreSpec::parse(Path::new("/data/store")).unwrap(), StoreSpec::Dir("/data/store".into()));
    assert_eq!(StoreSpec::parse(Path::new("s3://b/p/q")).unwrap(), StoreSpec::S3 { bucket: "b".into(), prefix: "p/q".into() });
    assert_eq!(StoreSpec::parse(Path::new("s3://b")).unwrap(), StoreSpec::S3 { bucket: "b".into(), prefix: String::new() });
    for bad in ["s3://", "s3:///p"] {
        assert!(StoreSpec::parse(Path::new(bad)).is_err(), "{bad}");
    }
}

/// A bad address is refused by every command, in a build with the feature too,
/// and before any local file is made.
#[test]
fn a_bad_address_is_refused_by_every_command() {
    every_command_refuses("s3://", &["--local-dir", "/nonexistent/never-made"], "the bucket name is missing");
}

#[cfg(not(feature = "s3"))]
#[test]
fn a_default_build_refuses_s3_by_feature_name() {
    every_command_refuses(S3, &[], slicefs_cli::store_spec::NO_FEATURE);
    // The options of S3 and a local directory change nothing: the build has no S3 code.
    every_command_refuses(S3, &["--local-dir", "/nonexistent/never-made", "--s3-endpoint", "http://127.0.0.1:1", "--s3-allow-http"], slicefs_cli::store_spec::NO_FEATURE);
}

#[cfg(feature = "s3")]
#[test]
fn s3_needs_a_local_dir() {
    every_command_refuses(S3, &[], slicefs_cli::store_spec::NEEDS_LOCAL);
    // An endpoint with a user name and a password is refused too, without its text.
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    let out = slicefs(dir.path(), &["--local-dir", local.to_str().unwrap(), "--s3-endpoint", "http://uinfo-name:uinfo-pass@127.0.0.1:1", "stats", S3]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(err.contains("must not have a user name or a password"), "{err}");
    assert!(!err.contains("uinfo"), "{err}");
    assert!(!local.exists(), "the refusal came before the local folder was made");
}

/// An error of an S3 store (here: nothing listens at the endpoint) has no
/// access key, no secret and no user info of a URL.
#[cfg(feature = "s3")]
#[test]
fn no_message_has_a_key() {
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    let args = ["--local-dir", local.to_str().unwrap(), "--s3-endpoint", "http://127.0.0.1:1", "--s3-allow-http", "--s3-path-style", "--s3-region", "us-east-1"];
    for cmd in [vec!["stats", S3], vec!["root", "list", S3], vec!["gc", S3]] {
        let mut all: Vec<&str> = args.to_vec();
        all.extend(cmd);
        let out = slicefs(dir.path(), &all);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_ne!(out.status.code(), Some(0), "{all:?}: nothing listens, yet it worked: {err}");
        assert!(!err.is_empty(), "{all:?}: no message");
        for secret in ["AKIAFAKEACCESSKEY0000", "fakesecretvalue", "never/in/a/message"] {
            assert!(!err.contains(secret), "{all:?}: {secret:?} in {err:?}");
            assert!(!String::from_utf8_lossy(&out.stdout).contains(secret), "{all:?}: {secret:?} on stdout");
        }
    }
}

#[test]
fn statfs_of_s3_is_large_and_fixed() {
    // 1 PiB, and all of it free, whatever the bucket holds.
    assert_eq!(S3_SPACE_BYTES, 1 << 50);
    let (blocks, bfree, bavail, bsize) = StoreSpace::of(Path::new(S3)).space().expect("a fixed size");
    assert_eq!((blocks, bfree, bavail), (bfree, blocks, blocks));
    assert_eq!(blocks * u64::from(bsize), S3_SPACE_BYTES);
    // A directory store has the size of its disk, not the fixed one.
    let dir = TempDir::new().unwrap();
    assert!(matches!(StoreSpace::of(dir.path()), StoreSpace::Dir(_)));
    let (b, _, _, s) = StoreSpace::of(dir.path()).space().expect("a disk");
    assert_ne!(b * u64::from(s), S3_SPACE_BYTES);
}
