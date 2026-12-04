//! The tool on a small S3 server in this process, with the login of the
//! standard variables.

#[allow(dead_code, reason = "not each part of the server is used here")]
#[path = "../../storage-s3/tests/common/stub.rs"]
mod stub_server;

use std::fs;
use std::process::{Command, Output, Stdio};
use stub_server::Stub;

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
