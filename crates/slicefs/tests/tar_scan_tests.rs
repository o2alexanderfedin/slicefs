//! The tar import scanner (OBJ-07, plan 49-12; D-5 of Phase 49).
//!
//! The scanner reads ustar, GNU and pax archives block by block and gives one
//! event per member with the byte spans of its headers and data. These tests
//! scan the output of the system `tar` (GNU tar on Linux, bsdtar on macOS).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use slicefs::tar::canon::{EntryKind, TarEntry};
use slicefs::tar::scan::{ScanError, ScanEvent, Scanner};

/// The size of a tar block.
const BLOCK: u64 = 512;

/// One scanned member: the entry and its spans.
#[derive(Debug)]
struct Member {
    entry: TarEntry,
    header_span: (u64, u64),
    data_span: (u64, u64),
}

/// The result of a scan to the end: the members, the end span and the trailer span.
#[derive(Debug)]
struct Scan {
    members: Vec<Member>,
    end_span: (u64, u64),
    trailer_span: (u64, u64),
}

/// Scans `bytes` to the end. The data of each member is read through
/// [`Scanner::data_reader`] and compared with the bytes of its data span.
fn scan(bytes: &[u8]) -> Result<Scan, ScanError> {
    let mut s = Scanner::new(bytes);
    let mut members = Vec::new();
    loop {
        match s.next_event()? {
            Some(ScanEvent::Member { entry, header_span, data_span }) => {
                let mut data = Vec::new();
                s.data_reader().read_to_end(&mut data).expect("data of a member in a byte slice");
                let (a, b) = (data_span.0 as usize, data_span.1 as usize);
                assert_eq!(data, bytes[a..b], "the data reader gives the bytes of the data span");
                members.push(Member { entry, header_span, data_span });
            }
            Some(ScanEvent::End { end_span, trailer_span }) => {
                assert!(s.next_event()?.is_none(), "no event after the end");
                let out = Scan { members, end_span, trailer_span };
                assert_tiles(&out, bytes.len() as u64);
                return Ok(out);
            }
            None => panic!("no event before the end event"),
        }
    }
}

fn round_up(n: u64) -> u64 {
    n.div_ceil(BLOCK) * BLOCK
}

/// The spans cover the stream from 0 to its end with no gap and no overlap;
/// only the padding after the data of a member is in no span.
fn assert_tiles(s: &Scan, len: u64) {
    let mut at = 0;
    for m in &s.members {
        assert_eq!(m.header_span.0, at, "a header span starts where the last member ends");
        assert_eq!(m.header_span.0 % BLOCK, 0);
        assert!(m.header_span.1 > m.header_span.0);
        assert_eq!(m.header_span.1 % BLOCK, 0);
        assert_eq!(m.data_span.0, m.header_span.1, "the data follows the headers");
        assert!(m.data_span.1 >= m.data_span.0);
        at = round_up(m.data_span.1);
    }
    assert_eq!(s.end_span.0, at, "the end span starts where the last member ends");
    assert_eq!(s.end_span.0 % BLOCK, 0, "the end span starts at a block boundary");
    assert!(s.end_span.1 - s.end_span.0 >= 2 * BLOCK, "the end span holds the two zero blocks");
    assert_eq!(s.trailer_span.0, s.end_span.1);
    assert_eq!(s.trailer_span.1, len, "the trailer span goes to the end of the stream");
}

/// The mtime of `p` in whole seconds, as tar keeps it (the link itself, not its target).
fn mtime(p: &Path) -> i64 {
    let m = std::fs::symlink_metadata(p).unwrap();
    m.modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

fn entry(root: &Path, name: &str, kind: EntryKind) -> TarEntry {
    let p = root.join(name.trim_end_matches('/'));
    let m = std::fs::symlink_metadata(&p).unwrap();
    TarEntry {
        path: name.as_bytes().to_vec(),
        kind,
        mode: m.mode() & 0o7777,
        uid: u64::from(m.uid()),
        gid: u64::from(m.gid()),
        mtime: mtime(&p),
    }
}

/// Runs the system `tar` with `args` in `dir`; fails when it does not exit 0.
fn system_tar(args: &[&str], dir: &Path) {
    let out = Command::new("tar")
        .args(args)
        .current_dir(dir)
        // bsdtar on macOS: no `._` AppleDouble members for extended attributes.
        .env("COPYFILE_DISABLE", "1")
        .output()
        .expect("no `tar` program on PATH; the test needs GNU tar or bsdtar");
    assert!(
        out.status.success(),
        "tar {args:?} failed: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The path of a member with no `/` at its end, as the key of a comparison.
fn key(path: &[u8]) -> Vec<u8> {
    path.strip_suffix(b"/").unwrap_or(path).to_vec()
}

#[test]
fn the_scanner_lists_what_tar_lists() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(root.join("d")).unwrap();
    std::fs::write(root.join("d/inner"), b"inner data").unwrap();
    std::fs::write(root.join("f0"), b"").unwrap();
    std::fs::write(root.join("f1"), b"x").unwrap();
    let big: Vec<u8> = (0..513u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(root.join("f513"), &big).unwrap();
    std::os::unix::fs::symlink("f1", root.join("sym")).unwrap();
    std::fs::hard_link(root.join("f513"), root.join("hard")).unwrap();

    // The expected facts come from the tree, not from the output of `tar -tv`.
    let want = [
        entry(&root, "d/", EntryKind::Dir),
        entry(&root, "d/inner", EntryKind::File { size: 10 }),
        entry(&root, "f0", EntryKind::File { size: 0 }),
        entry(&root, "f1", EntryKind::File { size: 1 }),
        entry(&root, "f513", EntryKind::File { size: 513 }),
        entry(&root, "sym", EntryKind::Symlink { target: b"f1".to_vec() }),
        entry(&root, "hard", EntryKind::HardLink { target: b"f513".to_vec() }),
    ];
    let contents: BTreeMap<&str, &[u8]> =
        [("d/inner", &b"inner data"[..]), ("f0", b""), ("f1", b"x"), ("f513", &big)].into();

    // The members in a fixed order: `f513` comes before its hard link `hard`.
    let archive = tmp.path().join("out.tar");
    system_tar(
        &["-cf", archive.to_str().unwrap(), "-C", root.to_str().unwrap(), "d", "f0", "f1", "f513", "sym", "hard"],
        tmp.path(),
    );
    let bytes = std::fs::read(&archive).unwrap();
    let got = scan(&bytes).expect("the scan of a system tar archive");

    let got_by_path: BTreeMap<Vec<u8>, &Member> = got.members.iter().map(|m| (key(&m.entry.path), m)).collect();
    assert_eq!(got_by_path.len(), got.members.len(), "each path once");
    let got_keys: BTreeSet<Vec<u8>> = got_by_path.keys().cloned().collect();
    let want_keys: BTreeSet<Vec<u8>> = want.iter().map(|e| key(&e.path)).collect();
    assert_eq!(got_keys, want_keys, "the member paths");
    for w in &want {
        let m = got_by_path[&key(&w.path)];
        let mut e = m.entry.clone();
        // A directory path ends with `/` in the archive.
        if w.kind == EntryKind::Dir {
            assert!(e.path.ends_with(b"/"), "a directory path ends with /: {:?}", e.path);
        }
        e.path = w.path.clone();
        assert_eq!(&e, w, "the entry of {}", String::from_utf8_lossy(&w.path));
        let name = String::from_utf8(key(&w.path)).unwrap();
        match contents.get(name.as_str()) {
            Some(data) => {
                let (a, b) = (m.data_span.0 as usize, m.data_span.1 as usize);
                assert_eq!(&bytes[a..b], *data, "the data span of {name} holds the file bytes");
            }
            None => assert_eq!(m.data_span.0, m.data_span.1, "{name} has no data"),
        }
    }
}
