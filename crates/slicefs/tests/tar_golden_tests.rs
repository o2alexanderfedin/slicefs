//! Golden vectors of the canonical tar writer, version 1 (D-3, Phase 49).
//!
//! The bytes of the writer are a one-way contract: a name made from the hash
//! of a tar view must stay true in later releases. These tests fix the bytes.
//! A test that fails here means the bytes of version 1 changed; the cure is a
//! version 2 writer, never a new fixture.
//!
//! The fixtures in `tests/fixtures/tar-v1/` were made one time by a separate
//! program that packs each field from the rules; no code here writes them.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use object_core::hash::{ObjectHasher, Sha256};
use slicefs::tar::canon::{EntryKind, TarEntry, TarError, TarWriter, header_bytes};

/// The mtime of most entries of the vectors.
const T: i64 = 1_700_000_000;

/// The data of a file of `size` bytes in every vector: `abc...z` again and again.
fn pattern(size: u64) -> Vec<u8> {
    (0..size).map(|i| b'a' + (i % 26) as u8).collect()
}

/// The bytes of `entries`, each file with [`pattern`] data, then the end blocks.
fn write_tar(entries: &[TarEntry]) -> Vec<u8> {
    let mut w = TarWriter::new(Vec::new());
    for e in entries {
        match e.kind {
            EntryKind::File { size } => {
                let data = pattern(size);
                w.entry(e, Some(&mut data.as_slice())).expect("entry");
            }
            _ => w.entry(e, None).expect("entry"),
        }
    }
    w.finish().expect("finish")
}

fn ent(path: &[u8], kind: EntryKind, mode: u32, mtime: i64) -> TarEntry {
    TarEntry { path: path.to_vec(), kind, mode, uid: 0, gid: 0, mtime }
}

fn owned(mut e: TarEntry, uid: u64, gid: u64) -> TarEntry {
    e.uid = uid;
    e.gid = gid;
    e
}

fn file(path: &[u8], mode: u32, mtime: i64, size: u64) -> TarEntry {
    ent(path, EntryKind::File { size }, mode, mtime)
}

fn dir(path: &[u8], mode: u32, mtime: i64) -> TarEntry {
    ent(path, EntryKind::Dir, mode, mtime)
}

fn symlink(path: &[u8], target: &[u8], mtime: i64) -> TarEntry {
    ent(path, EntryKind::Symlink { target: target.to_vec() }, 0o120777, mtime)
}

fn bytes(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// The golden vectors: the fixture name and its entries in canonical order.
fn vectors() -> Vec<(&'static str, Vec<TarEntry>)> {
    vec![
        // Byte order ("B" before "a"), a directory before its children,
        // directory paths with `/`, data sizes 0, 1, 511, 512 and 513.
        (
            "tree.tar",
            vec![
                owned(dir(b"B", 0o40755, T), 1000, 1000),
                owned(file(b"B/f511", 0o100644, T + 1, 511), 1000, 1000),
                owned(file(b"B/f512", 0o100600, T + 2, 512), 1000, 1000),
                file(b"a", 0o100644, T + 3, 0),
                dir(b"c", 0o40700, T + 4),
                dir(b"c/d", 0o40755, T + 5),
                file(b"c/d/f513", 0o100644, T + 6, 513),
                file(b"e", 0o100755, T + 7, 1),
            ],
        ),
        // Devices (a minor number at the 7-digit limit), a FIFO, a hard link
        // to an earlier path, a symlink.
        (
            "links.tar",
            vec![
                file(b"a", 0o100644, T, 3),
                ent(b"dev-block", EntryKind::Block { major: 8, minor: 0o7777777 }, 0o60660, T),
                ent(b"dev-char", EntryKind::Char { major: 1, minor: 3 }, 0o20666, T),
                ent(b"fifo", EntryKind::Fifo, 0o10644, T + 1),
                ent(b"h", EntryKind::HardLink { target: b"a".to_vec() }, 0o100644, T),
                symlink(b"s", b"a", T + 2),
            ],
        ),
        // A path of exactly 100 bytes (no pax), a path of 101 bytes (pax
        // `path`), a target of 150 bytes (pax `linkpath`), and both in one
        // pax header.
        (
            "long.tar",
            vec![
                dir(b"long", 0o40755, T),
                file(&bytes(&[b"long/", &[b'a'; 95]]), 0o100644, T, 1),
                file(&bytes(&[b"long/", &[b'b'; 96]]), 0o100644, T, 2),
                symlink(&bytes(&[b"long/", &[b'c'; 120]]), &bytes(&[b"target-", &[b'y'; 143]]), T),
                symlink(b"long/s", &bytes(&[b"target-", &[b'z'; 143]]), T),
            ],
        ),
        // gid at the 7-digit limit (no pax), mtime -1 and 8^11 (pax `mtime`),
        // mode bits above 0o7777 (dropped), uid and gid above the limit (pax
        // `uid` and `gid`, in the record order).
        (
            "numbers.tar",
            vec![
                owned(file(b"g", 0o100644, T, 1), 1000, 0o7777777),
                file(b"m", 0o100644, -1, 1),
                file(b"n", 0o1770644, 8_i64.pow(11), 1),
                owned(file(b"u", 0o100644, 8_i64.pow(11), 1), 2_097_152, 4_294_967_295),
            ],
        ),
        // Names that are not UTF-8, at most 100 bytes: raw bytes in the
        // ustar fields, no pax (D-4).
        (
            "rawname.tar",
            vec![file(b"f\xff.bin", 0o100644, T, 4), symlink(b"l\xfe", b"f\xff.bin", T)],
        ),
        // Names that are not UTF-8 and longer than 100 bytes (Q-49-1): one
        // `hdrcharset=BINARY` record before the `path` and `linkpath` records,
        // whose values are the raw bytes.
        (
            "rawlong.tar",
            vec![
                symlink(&bytes(&[b"raw\xfe", &[b'y'; 116]]), &bytes(&[b"tgt\xfd", &[b'z'; 116]]), T),
                file(&bytes(&[b"raw\xff", &[b'x'; 116]]), 0o100644, T, 5),
            ],
        ),
    ]
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tar-v1")
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_dir().join(name)).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

/// Fails with the first offset where `got` and `want` differ.
fn assert_same_bytes(name: &str, got: &[u8], want: &[u8]) {
    if got != want {
        let at = got.iter().zip(want).position(|(a, b)| a != b).unwrap_or(got.len().min(want.len()));
        panic!(
            "{name}: the writer bytes differ from the fixture at offset {at} (block {}, byte {}); \
             lengths {} and {}",
            at / 512,
            at % 512,
            got.len(),
            want.len()
        );
    }
}

/// Runs the `tar` on PATH with `args`; the test fails with its output when it
/// does not exit 0, or when no `tar` is on PATH.
fn system_tar(args: &[&OsStr], dir: &Path) -> String {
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
    let tar = write_tar(&[file(b"a", 0o100644, 0, 0)]);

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
    std::fs::write(&archive, write_tar(&[file(b"a", 0o100644, 0, 0)])).unwrap();
    let out = tmp.path().join("out");
    std::fs::create_dir(&out).unwrap();
    system_tar(&["-xpf".as_ref(), archive.as_os_str()], &out);

    let names: Vec<_> = std::fs::read_dir(&out).unwrap().map(|d| d.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("a")]);
    let m = std::fs::symlink_metadata(out.join("a")).unwrap();
    assert!(m.is_file());
    assert_eq!(m.len(), 0);
    assert_eq!(m.permissions().mode() & 0o7777, 0o644);
    assert_eq!(m.mtime(), 0);
}

#[test]
fn every_vector_equals_its_fixture() {
    for (name, entries) in vectors() {
        assert_same_bytes(name, &write_tar(&entries), &fixture(name));
    }
}

#[test]
fn sha256sums_match_the_fixtures() {
    let sums = String::from_utf8(fixture("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in sums.lines() {
        let (hex, name) = line.split_once("  ").expect("a line of `shasum -a 256`");
        let digest: String = Sha256.digest(&fixture(name)).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(digest, hex, "SHA-256 of {name}");
        listed.insert(name.to_string());
    }
    let on_disk: BTreeSet<String> = std::fs::read_dir(fixture_dir())
        .unwrap()
        .map(|d| d.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "SHA256SUMS")
        .collect();
    assert_eq!(listed, on_disk, "SHA256SUMS lists each fixture once");
    for (name, _) in vectors() {
        assert!(listed.contains(name), "{name} is in SHA256SUMS");
    }
}

#[test]
fn size_8gib_header() {
    let e = file(b"big", 0o100644, T, 8_u64.pow(11));
    let h = header_bytes(&e).unwrap();
    assert_same_bytes("size8g.hdr", &h, &fixture("size8g.hdr"));
    // A pax header, its records, then the ustar header with a size of zeros.
    assert_eq!(h.len(), 3 * 512);
    assert_eq!(h[156], b'x');
    assert!(h[512..].starts_with(b"19 size=8589934592\n"));
    assert_eq!(&h[1024 + 124..1024 + 136], b"00000000000\0");
}

#[test]
fn pax_record_length_crosses_a_power_of_ten() {
    // A record is "<len> path=<value>\n" and <len> counts its own digits:
    // 989 value bytes give 3 + 7 + 989 = 999; 990 bytes would give 1,000,
    // which has 4 digits, so the length is 1,001 (no record is 1,000 long).
    for (value_len, want) in [(989, &b"999 path="[..]), (990, &b"1001 path="[..])] {
        let path = vec![b'p'; value_len];
        let h = header_bytes(&file(&path, 0o100644, T, 0)).unwrap();
        let len: usize = std::str::from_utf8(&want[..want.len() - 6]).unwrap().parse().unwrap();
        assert!(h[512..].starts_with(want), "record of a {value_len}-byte path");
        assert_eq!(h[512 + len - 1], b'\n');
        assert_eq!(h[512 + len], 0, "NUL padding after the record");
        // The size field of the pax header is the record length.
        assert_eq!(&h[124..136], format!("{len:011o}\0").as_bytes());
    }
}

#[test]
fn bad_input_is_an_error_not_bytes() {
    let big = 0o10000000;
    let dev = ent(b"d", EntryKind::Char { major: big, minor: 0 }, 0o20644, T);
    assert!(matches!(header_bytes(&dev), Err(TarError::DeviceNumber(n)) if n == big));

    let short = file(b"f", 0o100644, T, 10);
    let mut w = TarWriter::new(Vec::new());
    let err = w.entry(&short, Some(&mut &b"123"[..])).unwrap_err();
    assert!(matches!(err, TarError::ShortData { expected: 10, got: 3 }), "{err:?}");

    for bad in [&b""[..], b"/abs", b"f/", b"a\0b"] {
        let err = header_bytes(&file(bad, 0o100644, T, 0)).unwrap_err();
        assert!(matches!(err, TarError::BadPath(_)), "{bad:?}: {err:?}");
    }
    for bad in [&b"/"[..], b"d//"] {
        let err = header_bytes(&dir(bad, 0o40755, T)).unwrap_err();
        assert!(matches!(err, TarError::BadPath(_)), "{bad:?}: {err:?}");
    }
    // A directory path with or without its `/` gives the same bytes.
    assert_eq!(header_bytes(&dir(b"d/", 0o40755, T)).unwrap(), header_bytes(&dir(b"d", 0o40755, T)).unwrap());
    for bad in [&b""[..], b"a\0b"] {
        let err = header_bytes(&symlink(b"s", bad, T)).unwrap_err();
        assert!(matches!(err, TarError::BadTarget(_)), "{bad:?}: {err:?}");
    }

    let long = file(b"f", 0o100644, T, 2);
    let mut w = TarWriter::new(Vec::new());
    let err = w.entry(&long, Some(&mut &b"123"[..])).unwrap_err();
    assert!(matches!(err, TarError::LongData { expected: 2 }), "{err:?}");

    // Data for an entry that is not a file, and no data for a file with
    // bytes: errors before any byte is written.
    let mut w = TarWriter::new(Vec::new());
    let err = w.entry(&dir(b"d", 0o40755, T), Some(&mut &b"x"[..])).unwrap_err();
    assert!(matches!(err, TarError::UnexpectedData), "{err:?}");
    let err = w.entry(&file(b"f", 0o100644, T, 2), None).unwrap_err();
    assert!(matches!(err, TarError::MissingData(2)), "{err:?}");
    assert!(w.finish().unwrap() == vec![0u8; 1024], "only the end blocks");
}

/// The entries of `root`, as relative paths in bytes.
fn walk(root: &Path, at: &Path, out: &mut BTreeSet<Vec<u8>>) {
    for d in std::fs::read_dir(at).unwrap() {
        let p = d.unwrap().path();
        out.insert(p.strip_prefix(root).unwrap().as_os_str().as_bytes().to_vec());
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            walk(root, &p, out);
        }
    }
}

/// Checks that the tree under `root` holds `entries` (devices left out):
/// names, types, sizes, data, permission bits, mtimes and link targets.
fn check_extracted(name: &str, root: &Path, entries: &[TarEntry]) {
    let want: BTreeSet<Vec<u8>> = entries
        .iter()
        .filter(|e| !matches!(e.kind, EntryKind::Char { .. } | EntryKind::Block { .. }))
        .map(|e| e.path.clone())
        .collect();
    let mut got = BTreeSet::new();
    walk(root, root, &mut got);
    assert_eq!(got, want, "{name}: the extracted names");

    for e in entries {
        let p = root.join(OsStr::from_bytes(&e.path));
        let what = format!("{name}: {}", String::from_utf8_lossy(&e.path));
        if matches!(e.kind, EntryKind::Char { .. } | EntryKind::Block { .. }) {
            continue;
        }
        let m = std::fs::symlink_metadata(&p).unwrap_or_else(|err| panic!("{what}: {err}"));
        assert_eq!(m.mtime(), e.mtime, "{what}: mtime");
        match &e.kind {
            EntryKind::File { size } => {
                assert!(m.is_file(), "{what}: a file");
                assert_eq!(std::fs::read(&p).unwrap(), pattern(*size), "{what}: data");
            }
            EntryKind::Dir => assert!(m.is_dir(), "{what}: a directory"),
            EntryKind::Symlink { target } => {
                assert!(m.file_type().is_symlink(), "{what}: a symlink");
                assert_eq!(std::fs::read_link(&p).unwrap().as_os_str().as_bytes(), &target[..], "{what}");
                continue; // the mode of a symlink is not kept on Linux
            }
            EntryKind::HardLink { target } => {
                let t = std::fs::symlink_metadata(root.join(OsStr::from_bytes(target))).unwrap();
                assert_eq!(m.ino(), t.ino(), "{what}: the same inode as its target");
            }
            EntryKind::Fifo => {
                use std::os::unix::fs::FileTypeExt;
                assert!(m.file_type().is_fifo(), "{what}: a FIFO");
            }
            EntryKind::Char { .. } | EntryKind::Block { .. } => unreachable!(),
        }
        assert_eq!(m.permissions().mode() & 0o7777, e.mode & 0o7777, "{what}: permission bits");
    }
}

#[test]
fn system_tar_reads_every_vector() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, entries) in vectors() {
        let archive = fixture_dir().join(name);
        let raw_names = entries.iter().any(|e| std::str::from_utf8(&e.path).is_err());
        let listing = system_tar(&["-tvf".as_ref(), archive.as_os_str()], tmp.path());
        assert_eq!(listing.lines().count(), entries.len(), "{name}: tar -tvf lists each entry");
        if raw_names && cfg!(target_os = "macos") {
            // APFS refuses a name that is not UTF-8 (EILSEQ), so the macOS
            // check of these vectors is the listing above; Linux extracts them.
            continue;
        }
        let out = tmp.path().join(name.trim_end_matches(".tar"));
        std::fs::create_dir(&out).unwrap();
        // Devices need root, so they are only listed.
        system_tar(&["-xpf".as_ref(), archive.as_os_str(), "--exclude".as_ref(), "dev-*".as_ref()], &out);
        check_extracted(name, &out, &entries);
    }
}
