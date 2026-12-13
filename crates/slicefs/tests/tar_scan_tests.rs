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

use slicefs::tar::canon::{EntryKind, TarEntry, TarWriter};
use slicefs::tar::scan::{MAX_META, PathError, ScanError, ScanEvent, Scanner, normalize_path};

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
                // A stream cut in the data: the reader fails, the next event is the error.
                let mut data = Vec::new();
                if s.data_reader().read_to_end(&mut data).is_ok() {
                    let (a, b) = (data_span.0 as usize, data_span.1 as usize);
                    assert_eq!(data, bytes[a..b], "the data reader gives the bytes of the data span");
                }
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

// ---------------------------------------------------------------------------
// Task 2: golden vectors, import fixtures, pax, GNU records, path rules.
// ---------------------------------------------------------------------------

fn fixture(dir: &str, name: &str) -> Vec<u8> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(dir).join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("fixture {}: {e}", p.display()))
}

/// The SHA-256 of `data` as lower-case hex.
fn sha256_hex(data: &[u8]) -> String {
    use object_core::hash::{ObjectHasher, Sha256};
    Sha256.digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The bytes that the canonical writer makes from the scanned members, with
/// the data of each file from its data span.
fn rewrite(bytes: &[u8], s: &Scan) -> Vec<u8> {
    let mut w = TarWriter::new(Vec::new());
    for m in &s.members {
        let data = &bytes[m.data_span.0 as usize..m.data_span.1 as usize];
        match m.entry.kind {
            EntryKind::File { .. } => w.entry(&m.entry, Some(&mut &data[..])).expect("entry"),
            _ => w.entry(&m.entry, None).expect("entry"),
        }
    }
    w.finish().expect("finish")
}

#[test]
fn each_golden_vector_scans_back_to_its_entries() {
    for name in ["tree.tar", "links.tar", "long.tar", "numbers.tar", "rawname.tar", "rawlong.tar"] {
        let bytes = fixture("tar-v1", name);
        let s = scan(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(!s.members.is_empty(), "{name}");
        assert_eq!(s.trailer_span.0, s.trailer_span.1, "{name}: no trailer");
        assert_eq!(rewrite(&bytes, &s), bytes, "{name}: the canonical writer makes the same bytes");
    }
}

#[test]
fn the_8gib_header_gives_its_size_then_a_cut_member() {
    let bytes = fixture("tar-v1", "size8g.hdr");
    let mut s = Scanner::new(&bytes[..]);
    match s.next_event().unwrap() {
        Some(ScanEvent::Member { entry, header_span, data_span }) => {
            assert_eq!(entry.kind, EntryKind::File { size: 8 << 30 });
            assert_eq!(header_span, (0, bytes.len() as u64));
            assert_eq!(data_span, (bytes.len() as u64, bytes.len() as u64 + (8 << 30)));
        }
        e => panic!("{e:?}"),
    }
    let ustar_at = bytes.len() as u64 - BLOCK;
    match s.next_event() {
        Err(ScanError::Truncated { offset }) => assert_eq!(offset, ustar_at),
        e => panic!("{e:?}"),
    }
    assert!(matches!(s.next_event(), Err(ScanError::Failed)), "no event after an error");
}

fn import(name: &str) -> Vec<u8> {
    fixture("tar-import", name)
}

fn tar_entry(path: &[u8], kind: EntryKind, mode: u32, uid: u64, mtime: i64) -> TarEntry {
    TarEntry { path: path.to_vec(), kind, mode, uid, gid: 0, mtime }
}

fn entries(s: &Scan) -> Vec<TarEntry> {
    s.members.iter().map(|m| m.entry.clone()).collect()
}

#[test]
fn gnu_long_records_give_the_path_and_the_link() {
    let bytes = import("gnu-long.tar");
    let s = scan(&bytes).unwrap();
    let long_name = [b"long/".as_slice(), &[b'n'; 150]].concat();
    let long_target = vec![b't'; 140];
    let t = 1_700_000_000;
    assert_eq!(
        entries(&s),
        vec![
            tar_entry(b"long/", EntryKind::Dir, 0o755, 0, t),
            tar_entry(b"long/hard", EntryKind::File { size: 15 }, 0o644, 0, t),
            tar_entry(&long_name, EntryKind::HardLink { target: b"long/hard".to_vec() }, 0o644, 0, t),
            tar_entry(b"long/sym", EntryKind::Symlink { target: long_target }, 0o777, 0, t),
        ]
    );
    // The `L` and `K` records are in the header spans: a header, a record block, the member header.
    for m in &s.members[2..] {
        assert_eq!(m.header_span.1 - m.header_span.0, 3 * BLOCK, "{:?}", m.entry.path);
    }
    assert_eq!(&bytes[s.members[1].data_span.0 as usize..s.members[1].data_span.1 as usize], b"long name data\n");
}

#[test]
fn pax_global_records_apply_to_all_later_members_and_x_overrides_them() {
    let bytes = import("pax-global.tar");
    let s = scan(&bytes).unwrap();
    assert_eq!(
        entries(&s),
        vec![
            // g: mtime 1000000000 and uid 7 replace the header values.
            tar_entry(b"a", EntryKind::File { size: 3 }, 0o644, 7, 1_000_000_000),
            // x: mtime 1700000123.75 for this member only, without its fraction.
            tar_entry(b"b", EntryKind::File { size: 2 }, 0o644, 7, 1_700_000_123),
            tar_entry(b"c", EntryKind::File { size: 0 }, 0o644, 7, 1_000_000_000),
            // A second g replaces the g mtime and keeps the g uid.
            tar_entry(b"d", EntryKind::File { size: 1 }, 0o644, 7, 1_600_000_000),
        ]
    );
    // The first member holds the g header (2 blocks) and its own header.
    assert_eq!(s.members[0].header_span, (0, 3 * BLOCK));
}

#[test]
fn base256_numbers_are_read() {
    let bytes = import("base256.tar");
    let s = scan(&bytes).unwrap();
    assert_eq!(
        entries(&s),
        vec![
            tar_entry(b"big", EntryKind::File { size: 5 }, 0o644, 1 << 40, 1_700_000_000),
            tar_entry(b"old", EntryKind::File { size: 0 }, 0o644, 0, -1),
        ]
    );
    let d = s.members[0].data_span;
    assert_eq!(&bytes[d.0 as usize..d.1 as usize], b"hello");
}

#[test]
fn bytes_after_the_end_blocks_are_the_trailer() {
    let bytes = import("trailer.tar");
    let s = scan(&bytes).unwrap();
    assert_eq!(entries(&s), vec![tar_entry(b"t", EntryKind::File { size: 13 }, 0o644, 0, 1_700_000_000)]);
    assert_eq!(s.end_span, (2 * BLOCK, 4 * BLOCK));
    assert_eq!(s.trailer_span, (4 * BLOCK, 4 * BLOCK + 1000));
    assert!(bytes[s.trailer_span.0 as usize..].iter().all(|&b| b != 0));
}

#[test]
fn the_ustar_prefix_is_part_of_the_path() {
    let s = scan(&import("ustar-prefix.tar")).unwrap();
    let path = [vec![b'q'; 120], b"/".to_vec(), vec![b'n'; 90]].concat();
    assert_eq!(entries(&s), vec![tar_entry(&path, EntryKind::File { size: 1 }, 0o644, 0, 1_700_000_000)]);
}

#[test]
fn sparse_and_multi_volume_members_are_refused() {
    for (name, flag, what) in [("sparse.tar", 'S', "sparse"), ("multivolume.tar", 'M', "multi-volume")] {
        match scan(&import(name)) {
            Err(e @ ScanError::Unsupported { offset: 0, typeflag, .. }) => {
                assert_eq!(typeflag, flag, "{name}");
                assert!(e.to_string().contains(what), "{name}: {e}");
            }
            e => panic!("{name}: {e:?}"),
        }
    }
}

#[test]
fn import_fixture_sums_match() {
    let sums = String::from_utf8(import("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in sums.lines() {
        let (sum, name) = line.split_once("  ").expect("<sum>  <name>");
        assert_eq!(sha256_hex(&import(name)), sum, "{name}");
        listed.insert(name.to_string());
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tar-import");
    let on_disk: BTreeSet<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != "SHA256SUMS" && n != "README")
        .collect();
    assert_eq!(listed, on_disk, "SHA256SUMS lists each fixture once");
    assert!(listed.len() >= 6);
}

#[test]
fn normalize_path_applies_the_d5_rules() {
    assert_eq!(normalize_path(b"./a//b/").unwrap(), b"a/b");
    assert_eq!(normalize_path(b"a/./b").unwrap(), b"a/b");
    assert_eq!(normalize_path(b"dir/").unwrap(), b"dir");
    assert_eq!(normalize_path(b"f\xff.bin").unwrap(), b"f\xff.bin", "raw bytes stay (D-4)");
    for root in [&b"."[..], b"./", b"", b".//./"] {
        assert_eq!(normalize_path(root).unwrap(), b"", "{root:?} is the root");
    }
    assert_eq!(normalize_path(b"/etc/x"), Err(PathError::Absolute));
    assert_eq!(normalize_path(b"//x"), Err(PathError::Absolute));
    assert_eq!(normalize_path(b"a/../b"), Err(PathError::DotDot));
    assert_eq!(normalize_path(b".."), Err(PathError::DotDot));
    assert_eq!(normalize_path(b"a/.."), Err(PathError::DotDot));
    assert_eq!(normalize_path(b"a\0b"), Err(PathError::Nul));
    // `...` and `..x` are names, not `..` parts.
    assert_eq!(normalize_path(b".../..x").unwrap(), b".../..x");
}

// Hand-packed headers for the cases that need no committed fixture.

/// A bad-input case: its name, the bytes after a good first member, and a
/// check of the error kind.
type Case = (&'static str, Vec<u8>, fn(&ScanError) -> bool);

/// One ustar header block with a right checksum.
fn hdr(name: &[u8], typeflag: u8, size: u64) -> Vec<u8> {
    let mut h = vec![0u8; BLOCK as usize];
    h[..name.len()].copy_from_slice(name);
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(b"14524770400\0");
    h[156] = typeflag;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    set_checksum(&mut h);
    h
}

fn set_checksum(h: &mut [u8]) {
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

fn padded(data: &[u8]) -> Vec<u8> {
    let mut v = data.to_vec();
    v.resize(round_up(data.len() as u64) as usize, 0);
    v
}

/// One pax record `"<len> <key>=<value>\n"`.
fn rec(key: &str, value: &[u8]) -> Vec<u8> {
    let base = key.len() + value.len() + 3;
    let mut len = base;
    while base + len.to_string().len() != len {
        len = base + len.to_string().len();
    }
    [format!("{len} {key}=").into_bytes(), value.to_vec(), b"\n".to_vec()].concat()
}

/// A header of type `flag` with `data` as its records.
fn meta(flag: u8, data: &[u8]) -> Vec<u8> {
    [hdr(b"././@PaxHeader", flag, data.len() as u64), padded(data)].concat()
}

fn file_member(name: &[u8], data: &[u8]) -> Vec<u8> {
    [hdr(name, b'0', data.len() as u64), padded(data)].concat()
}

fn end() -> Vec<u8> {
    vec![0; 2 * BLOCK as usize]
}

/// A reader of `head`, then `b'a'` bytes with no end; it counts the bytes read.
struct Endless<'a> {
    head: &'a [u8],
    read: u64,
}

impl Read for Endless<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = if !self.head.is_empty() {
            let n = self.head.len().min(buf.len());
            buf[..n].copy_from_slice(&self.head[..n]);
            self.head = &self.head[n..];
            n
        } else {
            buf.fill(b'a');
            buf.len()
        };
        self.read += n as u64;
        Ok(n)
    }
}

#[test]
fn metadata_above_1_mib_fails_before_it_is_read() {
    let big = MAX_META as u64 + 1;
    for &flag in b"xgLK" {
        let head = hdr(b"././@LongLink", flag, big);
        let mut r = Endless { head: &head, read: 0 };
        let mut s = Scanner::new(&mut r);
        match s.next_event() {
            Err(ScanError::TooBig { offset: 0, size, .. }) => assert_eq!(size, big),
            e => panic!("type {}: {e:?}", flag as char),
        }
        drop(s);
        assert!(r.read <= 2 * BLOCK, "type {}: {} bytes read", flag as char, r.read);
    }
}

#[test]
fn the_1_mib_limit_is_for_all_metadata_of_a_member() {
    // A long name of exactly 1 MiB (the name and its NUL) is read.
    let mut name = vec![b'n'; MAX_META - 1];
    name.push(0);
    let tar = [meta(b'L', &name), file_member(b"short", b""), end()].concat();
    let s = scan(&tar).unwrap();
    assert_eq!(s.members[0].entry.path.len(), MAX_META - 1);
    let mut sc = Scanner::new(&tar[..]);
    while sc.next_event().unwrap().is_some() {}
    let peak = sc.peak_held();
    assert!(peak >= MAX_META && peak <= MAX_META + 2 * BLOCK as usize, "the counter sees the long name: {peak}");

    // 600 KiB of pax records and a 600 KiB long name: together above 1 MiB.
    let path = vec![b'p'; 600 << 10];
    let records = rec("path", &path);
    let name = [vec![b'n'; 600 << 10], vec![0]].concat();
    let tar = [meta(b'x', &records), meta(b'L', &name), file_member(b"short", b""), end()].concat();
    let l_at = BLOCK + round_up(records.len() as u64);
    match scan(&tar) {
        Err(ScanError::TooBig { offset, .. }) => assert_eq!(offset, l_at),
        e => panic!("{e:?}"),
    }
}

#[test]
fn pax_paths_and_links_win_over_gnu_records_and_the_header() {
    let long = [b"dir/".as_slice(), &[b'x'; 200]].concat();
    let raw = b"raw\xfe/name".to_vec();
    let tar = [
        // `x` path over `L`, `x` linkpath over `K`.
        meta(b'L', b"from-L\0"),
        meta(b'K', b"link-from-K\0"),
        meta(b'x', &[rec("hdrcharset", b"BINARY"), rec("path", &raw), rec("linkpath", &long)].concat()),
        hdr(b"header-name", b'2', 0),
        // `L` and `K` over the header fields.
        meta(b'L', &[long.as_slice(), b"\0"].concat()),
        meta(b'K', b"k-target\0"),
        hdr(b"header-name-2", b'1', 0),
        // Unknown keys, uname and gname are dropped; size, uid, gid override.
        meta(
            b'x',
            &[rec("uname", b"someone"), rec("SCHILY.xattr.user.a", b"v"), rec("size", b"3"), rec("uid", b"9"), rec("gid", b"8")]
                .concat(),
        ),
        hdr(b"f", b'0', 0),
        padded(b"abc"),
        end(),
    ]
    .concat();
    let s = scan(&tar).unwrap();
    let e = entries(&s);
    assert_eq!(e[0].path, raw);
    assert_eq!(e[0].kind, EntryKind::Symlink { target: long.clone() });
    assert_eq!(e[1].path, long);
    assert_eq!(e[1].kind, EntryKind::HardLink { target: b"k-target".to_vec() });
    assert_eq!((e[2].kind.clone(), e[2].uid, e[2].gid), (EntryKind::File { size: 3 }, 9, 8));
    let d = s.members[2].data_span;
    assert_eq!(&tar[d.0 as usize..d.1 as usize], b"abc");
}

#[test]
fn a_pax_mtime_is_the_floor_of_its_value() {
    // GNU tar 1.34 lists `mtime=-1.5` as 23:59:59.5 of 1969-12-31: tv_sec -2.
    for (value, want) in [("-1.5", -2), ("-1.0", -1), ("-7", -7), ("1.5", 1), ("1700000123.75", 1_700_000_123)] {
        let tar = [meta(b'x', &rec("mtime", value.as_bytes())), file_member(b"f", b""), end()].concat();
        let s = scan(&tar).unwrap_or_else(|e| panic!("{value}: {e}"));
        assert_eq!(s.members[0].entry.mtime, want, "mtime={value}");
    }
}

#[test]
fn a_gnu_volume_label_is_skipped_into_the_next_header_span() {
    let tar = [hdr(b"label", b'V', 0), file_member(b"a", b"1"), end()].concat();
    let s = scan(&tar).unwrap();
    assert_eq!(s.members.len(), 1);
    assert_eq!(s.members[0].header_span, (0, 2 * BLOCK));
}

#[test]
fn bad_pax_and_refused_members_fail_with_their_offset() {
    let a = file_member(b"a", b"1");
    let at = a.len() as u64;
    let cases: Vec<Case> = vec![
        ("empty value", meta(b'x', &rec("uid", b"")), |e| matches!(e, ScanError::BadPax { .. })),
        ("empty path", meta(b'x', &rec("path", b"")), |e| matches!(e, ScanError::BadPax { .. })),
        ("bad length", meta(b'x', b"99 path=a\n"), |e| matches!(e, ScanError::BadPax { .. })),
        ("zero length", meta(b'x', b"0 path=a\n"), |e| matches!(e, ScanError::BadPax { .. })),
        ("no newline", meta(b'x', b"9 path=ab"), |e| matches!(e, ScanError::BadPax { .. })),
        ("no equals", meta(b'x', b"8 pathab\n"), |e| matches!(e, ScanError::BadPax { .. })),
        ("empty key", meta(b'x', b"6 =ab\n"), |e| matches!(e, ScanError::BadPax { reason: "a record has an empty key", .. })),
        ("bad size value", meta(b'x', &rec("size", b"12x")), |e| matches!(e, ScanError::BadNumber { field: "size", .. })),
        ("size above u64", meta(b'x', &rec("size", b"18446744073709551616")), |e| {
            matches!(e, ScanError::BadNumber { field: "size", .. })
        }),
        ("bad mtime", meta(b'x', &rec("mtime", b"1.2.3")), |e| matches!(e, ScanError::BadNumber { field: "mtime", .. })),
        ("sparse key", meta(b'x', &rec("GNU.sparse.major", b"1")), |e| matches!(e, ScanError::Unsupported { .. })),
        ("volume key", meta(b'x', &rec("GNU.volume.offset", b"10")), |e| matches!(e, ScanError::Unsupported { .. })),
        ("unknown type", hdr(b"q", b'Z', 0), |e| matches!(e, ScanError::Unsupported { typeflag: 'Z', .. })),
        ("data on a symlink", [hdr(b"s", b'2', 1), padded(b"x")].concat(), |e| {
            matches!(e, ScanError::Unsupported { typeflag: '2', .. })
        }),
        ("two x headers", [meta(b'x', &rec("uid", b"1")), meta(b'x', &rec("uid", b"2"))].concat(), |e| {
            matches!(e, ScanError::Orphan { .. })
        }),
    ];
    for (name, bad, kind) in cases {
        let tar = [a.clone(), bad, file_member(b"b", b"2"), end()].concat();
        match scan(&tar) {
            Err(e) => {
                assert!(kind(&e), "{name}: {e:?}");
                assert_eq!(e.offset(), Some(at), "{name}: the offset of the bad header");
            }
            Ok(s) => panic!("{name}: {s:?}"),
        }
    }
    // An `x` header with no member after it.
    let tar = [a.clone(), meta(b'x', &rec("uid", b"1")), end()].concat();
    assert!(matches!(scan(&tar), Err(ScanError::Orphan { offset }) if offset == at));
}

// ---------------------------------------------------------------------------
// Task 3: bad headers and a seeded mutation loop.
// ---------------------------------------------------------------------------

/// `hdr` with the bytes of one field replaced and the checksum made right again.
fn hdr_with(name: &[u8], typeflag: u8, size: u64, at: usize, field: &[u8]) -> Vec<u8> {
    let mut h = hdr(name, typeflag, size);
    h[at..at + field.len()].copy_from_slice(field);
    set_checksum(&mut h);
    h
}

#[test]
fn bad_headers_fail_with_the_offset_of_the_header() {
    let a = file_member(b"a", b"1");
    let at = a.len() as u64;
    let mut bad_sum = hdr(b"b", b'0', 0);
    bad_sum[0] = b'c';
    let mut signed = hdr(b"b\xe9", b'0', 0);
    let cases: Vec<Case> = vec![
        ("bad checksum", [bad_sum, end()].concat(), |e| matches!(e, ScanError::BadChecksum { .. })),
        ("non-octal size", [hdr_with(b"b", b'0', 0, 124, b"0000000009x\0"), end()].concat(), |e| {
            matches!(e, ScanError::BadNumber { field: "size", .. })
        }),
        ("bad magic", [hdr_with(b"b", b'0', 0, 257, b"ustaR\0"), end()].concat(), |e| {
            matches!(e, ScanError::BadMagic { .. })
        }),
        ("negative size", [hdr_with(b"b", b'0', 0, 124, &[0xff; 12]), end()].concat(), |e| {
            matches!(e, ScanError::BadNumber { field: "size", .. })
        }),
        ("size above u64", [hdr_with(b"b", b'0', 0, 124, &[0x80, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), end()].concat(), |e| {
            matches!(e, ScanError::BadNumber { field: "size", .. })
        }),
        ("mtime above i64", [hdr_with(b"b", b'0', 0, 136, &[0x80, 0, 0, 0, 0x80, 0, 0, 0, 0, 0, 0, 0]), end()].concat(), |e| {
            matches!(e, ScanError::BadNumber { field: "mtime", .. })
        }),
        ("devmajor above u32", [hdr_with(b"b", b'3', 0, 329, &[0x80, 0, 0, 1, 0, 0, 0, 0]), end()].concat(), |e| {
            matches!(e, ScanError::BadNumber { field: "devmajor", .. })
        }),
        ("size past the end of the stream", [hdr(b"b", b'0', 100_000), padded(b"x"), end()].concat(), |e| {
            matches!(e, ScanError::Truncated { .. })
        }),
        ("a header cut in the middle", hdr(b"b", b'0', 0)[..300].to_vec(), |e| matches!(e, ScanError::Truncated { .. })),
        ("pax records cut", hdr(b"././@PaxHeader", b'x', 2000)[..].to_vec(), |e| {
            matches!(e, ScanError::Truncated { .. })
        }),
        ("no end blocks", Vec::new(), |e| matches!(e, ScanError::MissingEnd { .. })),
        ("one zero block, then the end of the stream", vec![0; 512], |e| matches!(e, ScanError::MissingEnd { .. })),
        ("one zero block, then a member", [vec![0; 512], file_member(b"b", b"2"), end()].concat(), |e| {
            matches!(e, ScanError::LoneZeroBlock { .. })
        }),
    ];
    for (name, rest, kind) in cases {
        let tar = [a.clone(), rest].concat();
        let e = scan(&tar).map(|s| format!("{s:?}")).expect_err(name);
        assert!(kind(&e), "{name}: {e:?}");
        let want = if name == "one zero block, then the end of the stream" { at + BLOCK } else { at };
        assert_eq!(e.offset(), Some(want), "{name}: {e}");
    }

    // A checksum of signed bytes (some old tars) is accepted.
    signed[148..156].fill(b' ');
    let sum: i32 = signed.iter().map(|&b| i32::from(b as i8)).sum();
    signed[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let s = scan(&[a.clone(), signed, end()].concat()).expect("a signed checksum");
    assert_eq!(s.members[1].entry.path, b"b\xe9");
}

#[test]
fn a_data_reader_that_hits_the_end_gives_an_error_and_the_scan_stops() {
    let tar = [file_member(b"a", b"1"), hdr(b"b", b'0', 4096), padded(b"short")].concat();
    let mut s = Scanner::new(&tar[..]);
    assert!(matches!(s.next_event(), Ok(Some(ScanEvent::Member { .. }))));
    assert!(matches!(s.next_event(), Ok(Some(ScanEvent::Member { .. }))));
    let mut data = Vec::new();
    let err = s.data_reader().read_to_end(&mut data).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    assert_eq!(data.len(), BLOCK as usize, "the data reader gives the bytes there are");
    match s.next_event() {
        Err(ScanError::Truncated { offset }) => assert_eq!(offset, BLOCK * 2),
        e => panic!("{e:?}"),
    }
}

/// A seeded generator (splitmix64): the same seed gives the same cases.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// One mutation of `base`: flip bytes, cut the stream, or repeat a block.
fn mutate(base: &[u8], rng: &mut SplitMix) -> Vec<u8> {
    let mut v = base.to_vec();
    match rng.below(4) {
        0 => {
            let at = rng.below(v.len());
            v[at] ^= 1 << rng.below(8);
        }
        1 => {
            // A few bytes of one header block: the fields a scanner parses.
            let block = rng.below(v.len() / BLOCK as usize) * BLOCK as usize;
            for _ in 0..1 + rng.below(4) {
                let at = block + rng.below(BLOCK as usize);
                v[at] = rng.next() as u8;
            }
        }
        2 => v.truncate(rng.below(v.len())),
        _ => {
            let blocks = v.len() / BLOCK as usize;
            let from = rng.below(blocks) * BLOCK as usize;
            let to = rng.below(blocks + 1) * BLOCK as usize;
            let copy = v[from..from + BLOCK as usize].to_vec();
            v.splice(to..to, copy);
        }
    }
    v
}

/// Scans `bytes` to the end or to an error, reads the data of every other
/// member, and checks the RAM bound and the number of events.
fn scan_any(bytes: &[u8], read_data: bool) -> (usize, Result<(), ScanError>) {
    let mut s = Scanner::new(bytes);
    let mut events = 0;
    let out = loop {
        match s.next_event() {
            Ok(Some(ScanEvent::Member { .. })) => {
                events += 1;
                if read_data && events % 2 == 0 {
                    let _ = std::io::copy(&mut s.data_reader(), &mut std::io::sink());
                }
            }
            Ok(Some(ScanEvent::End { .. })) => events += 1,
            Ok(None) => break Ok(()),
            Err(e) => break Err(e),
        }
        // Each event takes at least one block, so a scan cannot loop.
        assert!(events <= bytes.len() / BLOCK as usize + 1, "more events than blocks");
    };
    assert!(s.peak_held() <= MAX_META + 2 * BLOCK as usize, "peak held {}", s.peak_held());
    (events, out)
}

#[test]
fn mutations_never_panic() {
    let seed = std::env::var("TAR_SCAN_SEED")
        .ok()
        .map(|s| s.parse::<u64>().expect("TAR_SCAN_SEED is a u64"))
        .unwrap_or(0x4912_5ca7);
    eprintln!("mutations_never_panic: TAR_SCAN_SEED={seed}");
    let mut inputs: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["tree.tar", "links.tar", "long.tar", "numbers.tar", "rawname.tar", "rawlong.tar", "size8g.hdr"] {
        inputs.push((format!("tar-v1/{name}"), fixture("tar-v1", name)));
    }
    for name in [
        "gnu-long.tar",
        "pax-global.tar",
        "base256.tar",
        "trailer.tar",
        "ustar-prefix.tar",
        "sparse.tar",
        "multivolume.tar",
    ] {
        inputs.push((format!("tar-import/{name}"), import(name)));
    }
    let mut rng = SplitMix(seed);
    let (mut ok, mut failed) = (0u32, 0u32);
    for (name, base) in &inputs {
        for case in 0..2000 {
            let input = mutate(base, &mut rng);
            let read_data = case % 2 == 0;
            let r = std::panic::catch_unwind(|| scan_any(&input, read_data));
            match r {
                Ok((_, Ok(()))) => ok += 1,
                Ok((_, Err(e))) => {
                    assert!(e.offset().is_some(), "{name} case {case}: an error with no offset: {e}");
                    assert!(e.offset().unwrap() <= input.len() as u64, "{name} case {case}: {e}");
                    failed += 1;
                }
                Err(_) => panic!("{name} case {case} panicked; replay with TAR_SCAN_SEED={seed}"),
            }
        }
    }
    eprintln!("mutations_never_panic: {ok} scans to the end, {failed} errors");
    assert!(ok > 0 && failed > 0, "the mutations give both outcomes");
}

/// POSIX: the `path` and `linkpath` of a pax `g` header name each later
/// member that has no `x`, `L` or `K` record. A later `g` header with other
/// keys keeps them. Before the `g` header, an old header (type NUL) whose
/// path ends with `/` is a directory.
#[test]
fn a_global_path_and_linkpath_name_the_later_members() {
    let tar = [
        hdr(b"olddir/", 0, 0),
        meta(b'g', &[rec("path", b"g-path"), rec("linkpath", b"g-link")].concat()),
        hdr(b"one", b'1', 0),
        meta(b'g', &rec("uid", b"77")),
        hdr(b"two", b'2', 0),
        meta(b'x', &rec("path", b"x-path")),
        hdr(b"three", b'2', 0),
        end(),
    ]
    .concat();
    let s = scan(&tar).unwrap();
    let e = entries(&s);
    assert_eq!((e[0].path.as_slice(), &e[0].kind), (b"olddir/".as_slice(), &EntryKind::Dir));
    assert_eq!((e[1].path.as_slice(), &e[1].kind, e[1].uid), (b"g-path".as_slice(), &EntryKind::HardLink { target: b"g-link".to_vec() }, 0));
    assert_eq!((e[2].path.as_slice(), &e[2].kind, e[2].uid), (b"g-path".as_slice(), &EntryKind::Symlink { target: b"g-link".to_vec() }, 77), "the second g keeps the path");
    assert_eq!((e[3].path.as_slice(), &e[3].kind), (b"x-path".as_slice(), &EntryKind::Symlink { target: b"g-link".to_vec() }), "x wins over g");
}

/// The global values count against the 1 MiB metadata limit. A merge holds
/// the records of the new `g` header, the old global values and the copy of
/// the path at one time: one `g` header of 400 KiB of path is read, a second
/// one fails.
#[test]
fn global_headers_above_1_mib_together_fail() {
    let path = vec![b'p'; 400 << 10];
    let first = meta(b'g', &rec("path", &path));
    let second_at = first.len() as u64;
    let tar = [first, meta(b'g', &rec("path", &path)), file_member(b"f", b""), end()].concat();
    match scan(&tar) {
        Err(ScanError::TooBig { offset, what, .. }) => assert_eq!((offset, what), (second_at, "pax global header")),
        e => panic!("{e:?}"),
    }
}

/// A reader that gives `Interrupted` before each read, and an error of kind
/// `Other` when it gets to byte `fail_at`.
struct Faulty<'a> {
    data: &'a [u8],
    at: usize,
    fail_at: usize,
    interrupt: bool,
}

impl Read for Faulty<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        if self.at == self.data.len() {
            return Ok(0);
        }
        if self.at >= self.fail_at {
            return Err(std::io::Error::other("the disk is gone"));
        }
        let n = buf.len().min(self.fail_at - self.at).min(self.data.len() - self.at);
        buf[..n].copy_from_slice(&self.data[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A read error of the input (not the end of it) is `ScanError::Io` with the
/// offset where the read failed, in a header, in pax records and in the data
/// that the scanner skips; `Interrupted` is read again. After the error each
/// call gives `ScanError::Failed`, which has no offset.
#[test]
fn a_read_error_of_the_input_names_its_offset() {
    let records = rec("path", b"from-pax");
    let tar = [file_member(b"a", &[7; 600]), meta(b'x', &records), file_member(b"b", b"1"), end()].concat();
    // All bytes, with an interrupt before each read: the scan works.
    let whole = Faulty { data: &tar, at: 0, fail_at: tar.len(), interrupt: false };
    let mut s = Scanner::new(whole);
    let mut paths = Vec::new();
    while let Some(ev) = s.next_event().unwrap() {
        if let ScanEvent::Member { entry, .. } = ev {
            paths.push(entry.path);
        }
    }
    assert_eq!(paths, [b"a".to_vec(), b"from-pax".to_vec()]);

    // In the data of `a` (skipped), in the pax records, in the header of `b`.
    for (fail_at, want) in [(700, 512), (1536 + 512 + 3, 1536 + 512), (1536 + 1024 + 100, 1536 + 1024 + 100)] {
        let r = Faulty { data: &tar, at: 0, fail_at, interrupt: false };
        let mut s = Scanner::new(r);
        let err = loop {
            match s.next_event() {
                Ok(Some(_)) => {}
                Ok(None) => panic!("fail at {fail_at}: the scan ended"),
                Err(e) => break e,
            }
        };
        assert!(matches!(err, ScanError::Io { .. }), "fail at {fail_at}: {err:?}");
        assert_eq!(err.offset(), Some(want), "fail at {fail_at}: {err}");
        let again = s.next_event().expect_err("the scan stays failed");
        assert!(matches!(again, ScanError::Failed), "{again:?}");
        assert_eq!(again.offset(), None);
    }
}
