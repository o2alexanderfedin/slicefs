//! Golden vectors of the canonical tar writer, version 1 (D-3, Phase 49).
//!
//! The bytes of the writer are a one-way contract: a name made from the hash
//! of a tar view must stay true in later releases. These tests fix the bytes.
//! A test that fails here means the bytes of version 1 changed; the cure is a
//! version 2 writer, never a new fixture.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

use slicefs::tar::canon::{EntryKind, TarEntry, TarWriter};

/// The bytes of `entries` with their file data, then the end blocks.
fn write_tar(entries: &[(TarEntry, Option<Vec<u8>>)]) -> Vec<u8> {
    let mut w = TarWriter::new(Vec::new());
    for (e, data) in entries {
        match data {
            Some(d) => w.entry(e, Some(&mut d.as_slice())).expect("entry"),
            None => w.entry(e, None).expect("entry"),
        }
    }
    w.finish().expect("finish")
}

fn file(path: &str, mode: u32, mtime: i64, data: &[u8]) -> (TarEntry, Option<Vec<u8>>) {
    let e = TarEntry {
        path: path.as_bytes().to_vec(),
        kind: EntryKind::File { size: data.len() as u64 },
        mode,
        uid: 0,
        gid: 0,
        mtime,
    };
    (e, Some(data.to_vec()))
}

/// Runs the `tar` on PATH with `args`; the test fails with its output when it
/// does not exit 0, or when no `tar` is on PATH.
fn system_tar(args: &[&str], dir: &Path) -> String {
    let out = Command::new("tar")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("no `tar` program on PATH; the cross-check needs GNU tar or bsdtar");
    assert!(
        out.status.success(),
        "tar {args:?} failed: {}\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn one_empty_file_is_hand_derived() {
    let tar = write_tar(&[file("a", 0o100644, 0, b"")]);

    // The header, field by field (POSIX ustar, rules 1, 3 and 4).
    let mut h = Vec::new();
    h.extend_from_slice(b"a"); // name
    h.resize(100, 0);
    h.extend_from_slice(b"0000644\0"); // mode: 0o100644 & 0o7777
    h.extend_from_slice(b"0000000\0"); // uid
    h.extend_from_slice(b"0000000\0"); // gid
    h.extend_from_slice(b"00000000000\0"); // size
    h.extend_from_slice(b"00000000000\0"); // mtime
    // The checksum is the sum of all header bytes, with the checksum field
    // read as 8 spaces:
    //   name "a"                          97
    //   mode "0000644\0"     4*48+54+52+52 = 350
    //   uid, gid "0000000\0"        2*7*48 = 672
    //   size, mtime "00000000000\0" 2*11*48 = 1056
    //   checksum as 8 spaces          8*32 = 256
    //   typeflag "0"                        48
    //   magic "ustar\0"  117+115+116+97+114 = 559
    //   version "00"                  2*48 = 96
    //   devmajor, devminor          2*7*48 = 672
    //   sum                                = 3806 = 0o7336
    h.extend_from_slice(b"007336\0 "); // checksum: 6 octal digits, NUL, space
    h.push(b'0'); // typeflag: file
    h.resize(h.len() + 100, 0); // linkname
    h.extend_from_slice(b"ustar\0"); // magic
    h.extend_from_slice(b"00"); // version
    h.resize(h.len() + 32, 0); // uname: empty
    h.resize(h.len() + 32, 0); // gname: empty
    h.extend_from_slice(b"0000000\0"); // devmajor
    h.extend_from_slice(b"0000000\0"); // devminor
    h.resize(512, 0); // prefix (never used) and pad

    let mut expected = h;
    expected.resize(512 + 1024, 0); // two zero end blocks, no record padding
    assert_eq!(tar.len(), 1536);
    assert_eq!(tar, expected);
}

#[test]
fn system_tar_extracts_one_empty_file() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("one.tar");
    std::fs::write(&archive, write_tar(&[file("a", 0o100644, 0, b"")])).unwrap();
    let out = tmp.path().join("out");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf", archive.to_str().unwrap()], &out);

    let names: Vec<_> = std::fs::read_dir(&out).unwrap().map(|d| d.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("a")]);
    let m = std::fs::symlink_metadata(out.join("a")).unwrap();
    assert!(m.is_file());
    assert_eq!(m.len(), 0);
    assert_eq!(m.permissions().mode() & 0o7777, 0o644);
    assert_eq!(m.mtime(), 0);
}
