//! The tool on a small S3 server in this process, with the login of the
//! standard variables.

#[allow(dead_code, reason = "not each part of the server is used here")]
#[path = "../../storage-s3/tests/common/stub.rs"]
mod stub_server;

use std::fs;
use std::process::{Command, Output, Stdio};
use stub_server::Stub;

/// The `LLVM_*` variables of this process. A coverage run sets
/// `LLVM_PROFILE_FILE`: with no such variable the instrumented child writes a
/// profile error to its stderr. No other variable of this machine goes to the
/// child.
fn coverage_vars() -> impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| k.starts_with("LLVM_")))
}

#[test]
fn the_commands_on_s3() {
    let stub = Stub::start();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    fs::write(&file, vec![7; 200_000]).unwrap();
    let run = |keys: bool, args: &[&str]| -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_slicefs-store"));
        c.args(["--store", "s3://bucket/some/prefix", "--path-style"])
            .arg("--scratch")
            .arg(dir.path())
            .args(args)
            .stdin(Stdio::null())
            // Nothing of this machine.
            .env_clear()
            .envs(coverage_vars())
            .env("HOME", dir.path())
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_ENDPOINT_URL_S3", &stub.url);
        if keys {
            c.env("AWS_ACCESS_KEY_ID", "ACCESSKEYTEXT")
                .env("AWS_SECRET_ACCESS_KEY", "SECRETKEYTEXT");
        }
        c.output().unwrap()
    };
    let good = |args: &[&str]| {
        let o = run(true, args);
        let text = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(o.status.success(), "{args:?}: {text}");
        o.stdout
    };
    good(&["put", "x", file.to_str().unwrap()]);
    assert_eq!(good(&["list"]), b"x\n");
    assert_eq!(good(&["get", "x", "-"]), vec![7; 200_000]);
    assert!(stub.seen().iter().any(|r| r.contains("some/prefix/name/x")));
    good(&["delete", "x"]);
    good(&["gc"]);
    assert_eq!(good(&["list"]), b"");
    // With no login there is an error, and no error has a key.
    let o = run(false, &["list"]);
    assert_eq!(o.status.code(), Some(1));
    stub.fault("GET ", |_, _| {
        Some(stub_server::error("403 Forbidden", "AccessDenied"))
    });
    let o = run(true, &["list"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("KEYTEXT"));
    // Plain HTTP to another host needs a flag.
    let o = run(true, &["--endpoint", "http://example.com", "list"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("plain HTTP"));
}

#[test]
fn make_bucket_runs_twice_and_refuses_a_directory_store() {
    let stub = Stub::start();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    fs::write(&file, b"small").unwrap();
    let run = |store: &str, args: &[&str]| -> Output {
        Command::new(env!("CARGO_BIN_EXE_slicefs-store"))
            .args(["--store", store, "--path-style"])
            .arg("--scratch")
            .arg(dir.path())
            .args(args)
            .stdin(Stdio::null())
            .env_clear()
            .envs(coverage_vars())
            .env("HOME", dir.path())
            .env("AWS_EC2_METADATA_DISABLED", "true")
            .env("AWS_ENDPOINT_URL_S3", &stub.url)
            .env("AWS_ACCESS_KEY_ID", "ACCESSKEYTEXT")
            .env("AWS_SECRET_ACCESS_KEY", "SECRETKEYTEXT")
            .output()
            .unwrap()
    };
    let s3 = "s3://made/prefix";
    for _ in 0..2 {
        let o = run(s3, &["make-bucket"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    assert!(run(s3, &["put", "small", file.to_str().unwrap()]).status.success());
    let o = run(s3, &["get", "small", "-"]);
    assert_eq!(o.stdout, b"small");
    // A directory store has no bucket.
    let o = run(dir.path().to_str().unwrap(), &["make-bucket"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("make-bucket needs an s3:// store"));
    // So has an address that is not an S3 address.
    let o = run("s3://bucket-only", &["make-bucket"]);
    assert_eq!(o.status.code(), Some(1));
}
