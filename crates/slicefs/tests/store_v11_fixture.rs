//! The format-11 fixture store of release v2.6.0 (Phase 52, issue #156).
//!
//! Store format 11 of release v2.6.0 is frozen. The fixture in
//! `tests/fixtures/store-v11/` was made one time by the official v2.6.0
//! release binary (see `MAKE.md` there); each later release must read it.
//! Each format change after 11 needs a read path or a conversion, and a test
//! against this fixture. A test that fails here means that this build cannot
//! read a v2.6.0 store; the cure is a read path or a conversion, never a new
//! fixture. Never make this fixture again and never edit its files.
//!
//! `MANIFEST` is the check contract: the refs of the store and, for each ref,
//! one entry line per file (`<path>  <sha256>  <size>  <mode>`), written by
//! `scripts/docker-linux-test/fixture-list.py` and read back through the
//! mounts of v2.6.0. `SHA256SUMS` holds the digests of the raw store files.
//! The tests copy the fixture into a temp dir first: opening a store writes
//! lock files, dirs and lease records, so the committed tree is never opened.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fuser::FileType;
use object_core::hash::{ObjectHasher, Sha256};
use slicefs::filesystem::SliceFsFilesystem;
use slicefs::handlers;
use slicefs::mount::StartArgs;
use slicefs::{App, Clock, Config, ManualClock};

/// The dirs of a store that the fixture keeps when v2.6.0 left a file there.
const STORE_DIRS: [&str; 7] = ["pack", "snap", "name", "branch", "gc", "lease", "moved"];

/// The dirs that opening a store makes (`storage/src/shared_dir.rs`); git
/// does not keep an empty dir, so the copy makes them.
const OPEN_DIRS: [&str; 8] = ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp"];

/// The text files beside the store data: they are not store files.
const TEXT_FILES: [&str; 4] = ["MANIFEST", "SHA256SUMS", "MAKE.md", "README.md"];

/// The read size of a file, as the lister reads it.
const PIECE: u32 = 64 * 1024;

// The POSIX type bits of `st_mode` (the same on Linux and macOS).
const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFLNK: u32 = 0o120_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFSOCK: u32 = 0o140_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/store-v11")
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256.digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// The path rule of MANIFEST: each byte from 0x21 to 0x7E except `%` stays;
/// every other byte is `%XX` (uppercase hex).
fn enc(raw: &[u8]) -> String {
    let mut out = String::new();
    for &b in raw {
        if (0x21..=0x7E).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A parsed MANIFEST.
struct Manifest {
    format: String,
    hash: String,
    made_by: String,
    /// `(name, kind, target)` in the order of the file.
    refs: Vec<(String, String, String)>,
    /// The entry lines of each ref.
    blocks: BTreeMap<String, Vec<String>>,
}

impl Manifest {
    fn read() -> Result<Self, String> {
        let text = std::fs::read_to_string(fixture_dir().join("MANIFEST")).map_err(|e| format!("MANIFEST: {e}"))?;
        let mut lines = text.lines();
        let mut field = |key: &str| -> Result<String, String> {
            let line = lines.next().ok_or(format!("MANIFEST has no line `{key}`"))?;
            line.strip_prefix(key).and_then(|v| v.strip_prefix(' ')).map(str::to_string).ok_or(format!("MANIFEST: `{line}` is not `{key} ...`"))
        };
        let format = field("format")?;
        let hash = field("hash")?;
        let made_by = field("made-by")?;
        let mut refs = Vec::new();
        let mut blocks = BTreeMap::new();
        let mut current: Option<String> = None;
        for line in lines {
            if let Some(rest) = line.strip_prefix("ref ") {
                let parts: Vec<&str> = rest.split(' ').collect();
                let [name, kind, target] = parts[..] else { return Err(format!("MANIFEST: a bad ref line `{line}`")) };
                refs.push((name.to_string(), kind.to_string(), target.to_string()));
            } else if let Some(name) = line.strip_prefix("entries ") {
                blocks.insert(name.to_string(), Vec::new());
                current = Some(name.to_string());
            } else if line.is_empty() {
                current = None;
            } else if let Some(name) = &current {
                blocks.get_mut(name).expect("the block of the current ref").push(line.to_string());
            } else {
                return Err(format!("MANIFEST: a line outside a block: `{line}`"));
            }
        }
        Ok(Manifest { format, hash, made_by, refs, blocks })
    }
}

/// Copy `from` to `to`, dirs and files.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), &target).unwrap();
        }
    }
}

/// A copy of the fixture store at `to`: each kept store dir, then the 8 dirs
/// that opening a store makes.
fn copy_store(to: &Path) {
    for d in STORE_DIRS {
        let from = fixture_dir().join(d);
        if from.is_dir() {
            copy_tree(&from, &to.join(d));
        }
    }
    for d in OPEN_DIRS {
        std::fs::create_dir_all(to.join(d)).unwrap();
    }
}

/// Every file under `dir`, as a path relative to `base` joined by `/`.
fn files(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if std::fs::symlink_metadata(&p).unwrap().is_dir() {
            files(base, &p, out);
        } else {
            out.insert(p.strip_prefix(base).unwrap().to_str().unwrap().to_string());
        }
    }
}

/// The type bits of `kind`, as the FUSE attribute of the mount gives them.
fn type_bits(kind: FileType) -> u32 {
    match kind {
        FileType::Directory => S_IFDIR,
        FileType::Symlink => S_IFLNK,
        FileType::NamedPipe => S_IFIFO,
        FileType::Socket => S_IFSOCK,
        FileType::CharDevice => S_IFCHR,
        FileType::BlockDevice => S_IFBLK,
        FileType::RegularFile => S_IFREG,
    }
}

/// The bytes of the regular file `ino`, read through the request handler in
/// steps of 64 KiB until an empty block.
fn read_all(fs: &SliceFsFilesystem, ino: u64, path: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        match handlers::handle_read(fs, ino, out.len() as u64, PIECE) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Ok(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => return Err(format!("read {path}: errno {e}")),
        }
    }
}

/// The MANIFEST entry lines of the tree of the mount `fs`, sorted by the raw
/// path bytes. Names are read as bytes (a name need not be UTF-8).
fn listing(fs: &SliceFsFilesystem) -> Result<Vec<String>, String> {
    let mut lines: BTreeMap<Vec<u8>, String> = BTreeMap::new();
    let mut todo: Vec<(u64, Vec<u8>)> = vec![(1, Vec::new())];
    while let Some((dir, prefix)) = todo.pop() {
        let mut names: Vec<(FileType, Vec<u8>)> = Vec::new();
        fs.readdir_entries(dir, 0, &mut |_, kind, name, _| {
            if name != b"." && name != b".." {
                names.push((kind, name.to_vec()));
            }
            ControlFlow::Continue(())
        })
        .map_err(|e| format!("readdir {}: errno {e}", enc(&prefix)))?;
        for (kind, name) in names {
            let mut raw = prefix.clone();
            if !raw.is_empty() {
                raw.push(b'/');
            }
            raw.extend_from_slice(&name);
            let path = enc(&raw);
            let (ino, meta) = fs.lookup_bytes(dir, &name).map_err(|e| format!("lookup {path}: errno {e}"))?;
            let mode = if meta.mode & S_IFMT == 0 { meta.mode | type_bits(kind) } else { meta.mode };
            let line = match mode & S_IFMT {
                S_IFDIR => {
                    todo.push((ino, raw.clone()));
                    format!("{path}  -  -  {mode:o}")
                }
                S_IFLNK => {
                    let target = fs.readlink_bytes(ino).map_err(|e| format!("readlink {path}: errno {e}"))?;
                    format!("{path}  {}  {}  120777", sha256_hex(&target), target.len())
                }
                S_IFREG => {
                    let data = read_all(fs, ino, &path)?;
                    format!("{path}  {}  {}  {mode:o}", sha256_hex(&data), data.len())
                }
                _ => return Err(format!("{path}: mode {mode:o} is not a file, a directory or a symlink")),
            };
            lines.insert(raw, line);
        }
    }
    Ok(lines.into_values().collect())
}

/// An `App` on a manual clock, with its local dir at `local` (outside the
/// copy of the store).
fn app(local: &Path) -> App {
    let config = Config::builder().local_dir(local).build().unwrap();
    App::builder(config).clock(ManualClock::new() as Arc<dyn Clock>).build().unwrap()
}

#[test]
fn sha256sums_match_the_fixture() {
    let dir = fixture_dir();
    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in sums.lines() {
        let (hex, name) = line.split_once("  ").expect("a line of `sha256sum`");
        let data = std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("store file {name}: {e}"));
        assert_eq!(sha256_hex(&data), hex, "SHA-256 of {name}");
        assert!(listed.insert(name.to_string()), "{name} is in SHA256SUMS once");
    }
    let mut on_disk = BTreeSet::new();
    files(&dir, &dir, &mut on_disk);
    for text in TEXT_FILES {
        on_disk.remove(text);
    }
    assert_eq!(listed, on_disk, "SHA256SUMS lists each store file of the fixture once");
    assert!(listed.iter().any(|n| n.starts_with("pack/")), "the fixture has a pack");
    for name in &listed {
        let top = name.split('/').next().unwrap();
        assert!(STORE_DIRS.contains(&top), "{name} is under a store dir");
    }
}

#[test]
fn the_tag_v1_reads_back() {
    let manifest = Manifest::read().unwrap();
    assert_eq!(manifest.format, "11");
    assert_eq!(manifest.hash, "blake3-256");
    assert!(manifest.made_by.starts_with("v2.6.0 "), "made-by {}", manifest.made_by);
    assert!(manifest.refs.iter().any(|(n, k, _)| n == "v1" && k == "tag"), "MANIFEST has the tag v1");
    let want = manifest.blocks.get("v1").expect("MANIFEST has the block entries v1");

    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    let app = app(&tmp.path().join("local"));
    let started = slicefs::mount::start(&app, &store, &StartArgs { root: Some("v1".into()), ..StartArgs::default() }, None).unwrap();
    assert!(started.fs.is_fixed(), "a mount of the tag v1 is a mount of one fixed commit");
    let got = listing(&started.fs);
    assert!(started.fs.shutdown(), "the shutdown must work");
    started.stop();
    assert_eq!(&got.unwrap(), want, "the listing of v1 equals the block entries v1 of MANIFEST");
}
