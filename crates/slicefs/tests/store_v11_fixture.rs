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
//!
//! One check reads the whole fixture with this build, on a temp copy: the
//! header (format, hash, a read open), the refs (name, kind, commit) against
//! the ref lines of MANIFEST, the tree of every ref (a tag through a mount of
//! the tag, the branch through a read-only mount) against its MANIFEST block,
//! and last the store files of the copy, which the reads must leave unchanged.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fuser::FileType;
use metadata::names::RefKind;
use object_core::hash::{ObjectHasher, Sha256};
use slicefs::filesystem::{ReadBytesHook, SliceFsFilesystem};
use slicefs::gc::{GcOptions, gc_report};
use slicefs::handlers;
use slicefs::header::{self, Want};
use slicefs::mount::StartArgs;
use slicefs::{App, Backend, Clock, Config, DirBackend, HostPlaces, Location, ManualClock, OpenMode, Parts, StoreOpener};
use storage_engine::conformance::counting::{Counts, CountingStore};
use storage_engine::{BranchLog, DirHome, OpenOptions, Tuning};

/// The dirs of a store that the fixture keeps when v2.6.0 left a file there.
const STORE_DIRS: [&str; 7] = ["pack", "snap", "name", "branch", "gc", "lease", "moved"];

/// The dirs that opening a store makes (`storage/src/shared_dir.rs`); git
/// does not keep an empty dir, so the copy makes them.
const OPEN_DIRS: [&str; 8] = ["pack", "snap", "name", "lease", "gc", "branch", "moved", "temp"];

/// The dirs of the copy whose files the reads must leave unchanged: not
/// `lease/` (lease records), `local/`, `ctl/` and `temp/` (parts of this
/// machine), and not the empty `lock-*` files at the root of the store.
/// `badcopy/` (#719, the records of bad copies) is not in the fixture: a read
/// of the fixture makes no such record.
const CHECKED_DIRS: [&str; 7] = ["pack", "snap", "name", "branch", "gc", "moved", "badcopy"];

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
                if refs.iter().any(|(n, _, _)| n == name) {
                    return Err(format!("MANIFEST: two ref lines for {name}"));
                }
                refs.push((name.to_string(), kind.to_string(), target.to_string()));
            } else if let Some(name) = line.strip_prefix("entries ") {
                if blocks.insert(name.to_string(), Vec::new()).is_some() {
                    return Err(format!("MANIFEST: two blocks `entries {name}`"));
                }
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

/// A file that Finder writes into a dir it shows; it is never a store file.
const FINDER_FILE: &str = ".DS_Store";

/// Copy `from` to `to`, dirs and files (not a [`FINDER_FILE`]).
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_name() == FINDER_FILE {
            continue;
        }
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

/// Every file under `dir` (not a [`FINDER_FILE`]), as a path relative to
/// `base` joined by `/`.
fn files(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        if e.file_name() == FINDER_FILE {
            continue;
        }
        let p = e.path();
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
/// steps of 64 KiB until an empty block. The loop is bounded by `size` (the
/// size attribute): a reader that gives more bytes than `size` is an error.
fn read_all(fs: &SliceFsFilesystem, ino: u64, size: u64, path: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while out.len() as u64 <= size {
        match handlers::handle_read(fs, ino, out.len() as u64, PIECE) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Ok(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => return Err(format!("read {path}: errno {e}")),
        }
    }
    Err(format!("read {path}: more than the size attribute {size} bytes"))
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
                    // The size of the line is the size attribute, and the
                    // read must give exactly that many bytes.
                    let data = read_all(fs, ino, meta.size, &path)?;
                    if data.len() as u64 != meta.size {
                        return Err(format!("{path}: the size attribute is {}, the read gave {} bytes", meta.size, data.len()));
                    }
                    format!("{path}  {}  {}  {mode:o}", sha256_hex(&data), meta.size)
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

/// The raw bytes of a MANIFEST path (the reverse of [`enc`]). A `%` that is
/// not followed by two hex digits is an error.
fn dec(path: &str) -> Result<Vec<u8>, String> {
    let b = path.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).ok_or(format!("{path}: a bad %XX"))?;
            out.push(u8::from_str_radix(std::str::from_utf8(hex).expect("hex digits"), 16).expect("two hex digits"));
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// The entry lines of one ref, by the raw bytes of the path; the value is the
/// fields of the line (path, sha256, size, mode). Two lines with the same
/// path are an error.
fn by_path(lines: &[String]) -> Result<BTreeMap<Vec<u8>, Vec<String>>, String> {
    let mut out = BTreeMap::new();
    for l in lines {
        let fields: Vec<String> = l.split("  ").map(str::to_string).collect();
        let raw = dec(&fields[0])?;
        if out.insert(raw, fields).is_some() {
            return Err(format!("{}: two lines with this path", l.split("  ").next().unwrap_or(l)));
        }
    }
    Ok(out)
}

/// Compare the listing `got` of the ref `name` with its MANIFEST block
/// `want`. The first difference in path order is the error.
fn compare(name: &str, got: &[String], want: &[String]) -> Result<(), String> {
    let got = by_path(got).map_err(|e| format!("ref {name}: the tree: {e}"))?;
    let want = by_path(want).map_err(|e| format!("ref {name}: MANIFEST: {e}"))?;
    let paths: BTreeSet<&Vec<u8>> = got.keys().chain(want.keys()).collect();
    for raw in paths {
        let path = enc(raw);
        match (got.get(raw), want.get(raw)) {
            (Some(g), Some(w)) => {
                for (i, field) in [(1, "sha256"), (2, "size"), (3, "mode")] {
                    let (g, w) = (g.get(i).map_or("?", String::as_str), w.get(i).map_or("?", String::as_str));
                    if g != w {
                        return Err(format!("ref {name}: {path}: {field} is {g}, MANIFEST has {w}"));
                    }
                }
            }
            (None, _) => return Err(format!("ref {name}: {path}: in MANIFEST, not in the tree")),
            (_, None) => return Err(format!("ref {name}: {path}: in the tree, not in MANIFEST")),
        }
    }
    Ok(())
}

/// The refs of `store` as `name -> (kind, commit)`: a damaged ref and a ref
/// that is not a branch or a tag are errors.
fn store_refs(app: &App, store: &Path) -> Result<BTreeMap<String, (String, String)>, String> {
    let refs = slicefs::open::ref_map(app, store).map_err(|e| format!("refs: {e}"))?.list_all().map_err(|e| format!("refs: {e}"))?;
    let mut out = BTreeMap::new();
    for r in &refs {
        let name = r.name().unwrap_or(&r.engine_name).to_string();
        if let Some(why) = &r.damaged {
            return Err(format!("ref {name}: damaged: {why}"));
        }
        let kind = match r.kind {
            RefKind::Branch => "branch",
            RefKind::Tag => "tag",
            other => return Err(format!("ref {name}: the kind {other:?} is not a branch or a tag")),
        };
        if out.insert(name.clone(), (kind.to_string(), r.commit_key().to_hex())).is_some() {
            return Err(format!("ref {name}: two refs have this name"));
        }
    }
    Ok(out)
}

/// Mount the ref `name` of `store` (a tag through a mount of the tag, a
/// branch read-only at the commit it opened), run `on_start` on the file
/// system, and give its listing. The mount stops also when the listing fails.
fn ref_listing(app: &App, store: &Path, name: &str, kind: &str, on_start: &dyn Fn(&SliceFsFilesystem)) -> Result<Vec<String>, String> {
    let tag = kind == "tag";
    let args = if tag {
        StartArgs { root: Some(name.to_string()), ..StartArgs::default() }
    } else {
        StartArgs { read_only: true, branch: Some(name.to_string()), follow_interval_secs: Some(0), ..StartArgs::default() }
    };
    let started = slicefs::mount::start(app, store, &args, None).map_err(|e| format!("ref {name}: mount: {e}"))?;
    on_start(&started.fs);
    let got = listing(&started.fs);
    let down = !tag || started.fs.shutdown();
    started.stop();
    let got = got.map_err(|e| format!("ref {name}: {e}"))?;
    if !down {
        return Err(format!("ref {name}: the shutdown of the mount failed"));
    }
    Ok(got)
}

/// Read the whole fixture with this build: the header, the refs, the tree of
/// every ref, and then the store files of `store`, which must be unchanged.
/// `store` is a temp copy (`copy_store`), `local` the local dir of the `App`
/// (outside the copy). `on_start` runs on the file system of each mount, right
/// after its start. The first difference is the error.
fn check_fixture(manifest: &Manifest, store: &Path, local: &Path, on_start: &dyn Fn(&SliceFsFilesystem)) -> Result<(), String> {
    let app = app(local);

    // The header.
    let h = header::read_parsed(&app, store).map_err(|e| format!("header: {e}"))?.ok_or("header: the store has no header")?;
    if h.format.to_string() != manifest.format {
        return Err(format!("header: format is {}, MANIFEST has {}", h.format, manifest.format));
    }
    let hash = h.hash().unwrap_or("blake3-256");
    if hash != manifest.hash {
        return Err(format!("header: hash is {hash}, MANIFEST has {}", manifest.hash));
    }
    // The promise covers read only: the access of the open is not checked.
    header::check(&app, store, Want::Read).map_err(|e| format!("header: the read open fails: {e}"))?;

    // The refs.
    let got = store_refs(&app, store)?;
    let want: BTreeMap<String, (String, String)> = manifest.refs.iter().map(|(n, k, t)| (n.clone(), (k.clone(), t.clone()))).collect();
    for name in got.keys().chain(want.keys()).collect::<BTreeSet<_>>() {
        match (got.get(name), want.get(name)) {
            (Some(g), Some(w)) if g != w => return Err(format!("ref {name}: is {} {}, MANIFEST has {} {}", g.0, g.1, w.0, w.1)),
            (None, _) => return Err(format!("ref {name}: in MANIFEST, not in the store")),
            (_, None) => return Err(format!("ref {name}: in the store, not in MANIFEST")),
            _ => {}
        }
    }

    // The tree of every ref.
    for (name, kind, _) in &manifest.refs {
        let want = manifest.blocks.get(name).ok_or(format!("ref {name}: MANIFEST has no block entries {name}"))?;
        compare(name, &ref_listing(&app, store, name, kind, on_start)?, want)?;
    }

    // The store files of the copy.
    let sums = std::fs::read_to_string(fixture_dir().join("SHA256SUMS")).map_err(|e| format!("SHA256SUMS: {e}"))?;
    let mut want = BTreeMap::new();
    for line in sums.lines() {
        let (hex, path) = line.split_once("  ").ok_or(format!("SHA256SUMS: a bad line `{line}`"))?;
        if !path.starts_with("lease/") {
            want.insert(path.to_string(), hex.to_string());
        }
    }
    let mut now = BTreeSet::new();
    for d in CHECKED_DIRS {
        if store.join(d).is_dir() {
            files(store, &store.join(d), &mut now);
        }
    }
    for path in want.keys().chain(now.iter()).collect::<BTreeSet<_>>() {
        match (want.get(path), now.contains(path)) {
            (Some(hex), true) => {
                let data = std::fs::read(store.join(path)).map_err(|e| format!("the store file {path}: {e}"))?;
                if sha256_hex(&data) != *hex {
                    return Err(format!("the read changed the store file {path}"));
                }
            }
            (None, _) => return Err(format!("the read made the store file {path}")),
            (Some(_), false) => return Err(format!("the read removed the store file {path}")),
        }
    }
    Ok(())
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

/// [`check_fixture`] on a new temp copy of the fixture, with its local dir
/// beside the copy.
fn run_check(manifest: &Manifest, on_start: &dyn Fn(&SliceFsFilesystem)) -> Result<(), String> {
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    check_fixture(manifest, &store, &tmp.path().join("local"), on_start)
}

/// The first ref of MANIFEST, and the index and path of the first regular
/// file with a size above 0 in its block.
fn first_file(manifest: &Manifest) -> (String, usize, String) {
    let name = manifest.refs[0].0.clone();
    let (i, path) = manifest.blocks[&name]
        .iter()
        .enumerate()
        .find_map(|(i, l)| {
            let f: Vec<&str> = l.split("  ").collect();
            (f.len() == 4 && f[3].starts_with("100") && f[2] != "0").then(|| (i, f[0].to_string()))
        })
        .expect("the block of the first ref has a regular file with data");
    (name, i, path)
}

#[test]
fn the_fixture_reads_back_on_every_ref() {
    let manifest = Manifest::read().unwrap();
    assert!(manifest.made_by.starts_with("v2.6.0 "), "made-by {}", manifest.made_by);
    let result = run_check(&manifest, &|_| {});
    assert!(result.is_ok(), "the fixture check fails: {}", result.unwrap_err());
}

#[test]
fn a_broken_read_path_fails_the_check() {
    let manifest = Manifest::read().unwrap();

    // Control: an identity hook on each mount, which counts its calls.
    let counters: Arc<Mutex<Vec<Arc<AtomicUsize>>>> = Arc::default();
    let seen = Arc::clone(&counters);
    let identity = move |fs: &SliceFsFilesystem| {
        let n = Arc::new(AtomicUsize::new(0));
        seen.lock().unwrap().push(Arc::clone(&n));
        let hook: ReadBytesHook = Arc::new(move |_ino: u64, _bytes: &mut Vec<u8>| {
            n.fetch_add(1, Ordering::Relaxed);
        });
        fs.test_set_read_bytes_hook(Some(hook));
    };
    let result = run_check(&manifest, &identity);
    assert!(result.is_ok(), "the check with an identity hook fails: {}", result.unwrap_err());
    let counts: Vec<usize> = counters.lock().unwrap().iter().map(|n| n.load(Ordering::Relaxed)).collect();
    assert_eq!(counts.len(), manifest.refs.len(), "one hook per mount of a ref");
    assert!(counts.iter().all(|&n| n > 0), "the hook runs on the read path of each mount: {counts:?}");

    // Broken: flip the first byte of each reply that is not empty.
    let flip = |fs: &SliceFsFilesystem| {
        let hook: ReadBytesHook = Arc::new(|_ino: u64, bytes: &mut Vec<u8>| {
            if let Some(b) = bytes.first_mut() {
                *b ^= 0xFF;
            }
        });
        fs.test_set_read_bytes_hook(Some(hook));
    };
    let err = run_check(&manifest, &flip).expect_err("a broken read path fails the check");
    let (name, _, path) = first_file(&manifest);
    assert!(err.contains(&format!("ref {name}: {path}: sha256 ")), "the error names the ref, the path and sha256: {err}");

    // Broken: one byte more on each reply that is not empty. The read stops
    // at the size attribute and fails; it does not run on.
    let longer = |fs: &SliceFsFilesystem| {
        let hook: ReadBytesHook = Arc::new(|_ino: u64, bytes: &mut Vec<u8>| {
            if !bytes.is_empty() {
                bytes.push(0);
            }
        });
        fs.test_set_read_bytes_hook(Some(hook));
    };
    let err = run_check(&manifest, &longer).expect_err("a read past the size attribute fails the check");
    assert!(err.starts_with(&format!("ref {name}: read ")) && err.contains("more than the size attribute"), "the error names the ref and the read: {err}");

    // Broken: one byte less on each reply that is not empty. The data is
    // then shorter than the size attribute.
    let shorter = |fs: &SliceFsFilesystem| {
        let hook: ReadBytesHook = Arc::new(|_ino: u64, bytes: &mut Vec<u8>| {
            bytes.pop();
        });
        fs.test_set_read_bytes_hook(Some(hook));
    };
    let err = run_check(&manifest, &shorter).expect_err("a read shorter than the size attribute fails the check");
    assert!(err.starts_with(&format!("ref {name}: ")) && err.contains(": the size attribute is "), "the error names the ref and the size attribute: {err}");
}

#[test]
fn a_changed_manifest_fails_the_check() {
    let (name, i, path) = first_file(&Manifest::read().unwrap());

    // One changed sha256.
    let mut manifest = Manifest::read().unwrap();
    let line = &mut manifest.blocks.get_mut(&name).unwrap()[i];
    let mut fields: Vec<String> = line.split("  ").map(str::to_string).collect();
    fields[1] = "0".repeat(64);
    *line = fields.join("  ");
    let err = run_check(&manifest, &|_| {}).expect_err("a changed sha256 fails the check");
    assert!(err.contains(&format!("{path}: sha256 ")), "the error names the path and sha256: {err}");

    // One removed entry.
    let mut manifest = Manifest::read().unwrap();
    manifest.blocks.get_mut(&name).unwrap().remove(i);
    let err = run_check(&manifest, &|_| {}).expect_err("a removed entry fails the check");
    assert!(err.contains(&format!("{path}: in the tree, not in MANIFEST")), "the error names the path: {err}");

    // One entry line two times.
    let mut manifest = Manifest::read().unwrap();
    let block = manifest.blocks.get_mut(&name).unwrap();
    block.insert(i, block[i].clone());
    let err = run_check(&manifest, &|_| {}).expect_err("a line two times fails the check");
    assert!(err.contains(&format!("{path}: two lines with this path")), "the error names the path: {err}");

    // One changed ref target.
    let mut manifest = Manifest::read().unwrap();
    let (changed, _, target) = &mut manifest.refs[1];
    let last = if target.ends_with('0') { "1" } else { "0" };
    target.replace_range(target.len() - 1.., last);
    let changed = changed.clone();
    let err = run_check(&manifest, &|_| {}).expect_err("a changed ref target fails the check");
    assert!(err.starts_with(&format!("ref {changed}: ")), "the error names the ref: {err}");
}

/// The packs and snapshot objects of the store `store` (path, sha256 of the
/// bytes): they never change after they are made.
fn immutable_files(store: &Path) -> BTreeMap<String, String> {
    let mut names = BTreeSet::new();
    for d in ["pack", "snap"] {
        if store.join(d).is_dir() {
            files(store, &store.join(d), &mut names);
        }
    }
    names.into_iter().map(|n| (n.clone(), sha256_hex(&std::fs::read(store.join(&n)).unwrap()))).collect()
}

/// The new file of [`write_and_check`] and its bytes.
const WRITTEN: &str = "written.bin";

/// A writable mount of the branch `branch` of the copy `store` with `app`:
/// a new file [`WRITTEN`], 16 bytes in the middle of `data/random.bin`, and a
/// clean shutdown with the final commit. Then the branch reads back (a
/// read-only mount) with the new file, the changed file and every other entry
/// of its block of MANIFEST; every tag reads back as before; and the packs and
/// snapshot objects of the copy are unchanged (the write only added packs).
/// Gives the entry lines of the branch after the write.
fn write_and_check(app: &App, store: &Path, manifest: &Manifest, branch: &str) -> Vec<String> {
    let before = immutable_files(store);
    assert!(!before.is_empty(), "the fixture has packs");

    // The write: a new file, and 16 bytes in the middle of `data/random.bin`.
    let new_bytes: Vec<u8> = (0..30_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let patch = [0xA5u8; 16];
    let at = 1_000usize;
    let args = StartArgs { branch: Some(branch.to_string()), commit_interval_secs: 0, ..StartArgs::default() };
    let started = slicefs::mount::start(app, store, &args, None).expect("a writable mount of the v2.6.0 branch");
    let fs = &started.fs;
    let (data, _) = fs.lookup_bytes(1, b"data").expect("the dir data");
    let (old, meta) = fs.lookup_bytes(data, b"random.bin").expect("data/random.bin");
    let old_bytes = read_all(fs, old, meta.size, "data/random.bin").unwrap();
    let mut changed = old_bytes.clone();
    changed[at..at + patch.len()].copy_from_slice(&patch);
    let handlers::OpenResult::Ok(fh, _) = handlers::handle_open(fs, old, libc::O_RDWR) else { panic!("open data/random.bin") };
    assert!(matches!(handlers::handle_write(fs, fh, at as u64, &patch), handlers::WriteResult::Ok(16)), "patch data/random.bin");
    assert!(matches!(handlers::handle_release(fs, old, fh), handlers::EmptyResult::Ok), "release data/random.bin");
    write_new(fs, WRITTEN, &new_bytes);
    assert!(started.fs.shutdown(), "the final commit of the branch must work");
    started.stop();

    // The branch has the new file and the changed file, and every other entry
    // of its block of MANIFEST.
    let mut want = manifest.blocks[branch].clone();
    let old_line = want.iter().position(|l| l.starts_with("data/random.bin  ")).expect("MANIFEST has data/random.bin");
    want[old_line] = entry_line("data/random.bin", &changed);
    want.push(entry_line(WRITTEN, &new_bytes));
    let got = ref_listing(app, store, branch, "branch", &|_| {}).expect("a read-only mount of the written branch");
    compare(branch, &got, &want).unwrap_or_else(|e| panic!("the branch after the write: {e}"));

    // Every tag reads back as before (`fixture-clone` is at the old head, and
    // `data/random-copy.bin` there has the same bytes as the old random.bin).
    check_tags(app, store, manifest);

    // The packs and snapshot objects of the fixture are unchanged; the write
    // only added packs.
    let after = immutable_files(store);
    for (path, hex) in &before {
        assert_eq!(after.get(path), Some(hex), "the store file {path} is unchanged by the write");
    }
    assert!(after.len() > before.len(), "the write added packs");
    want
}

/// The entry line of MANIFEST of the regular file `path` with `bytes`.
fn entry_line(path: &str, bytes: &[u8]) -> String {
    format!("{path}  {}  {}  100644", sha256_hex(bytes), bytes.len())
}

/// Make the file `name` at the root of `fs` with `bytes`.
fn write_new(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(fs, 1, name, 0o100_644, 0o022, (501, 20), libc::O_RDWR) else {
        panic!("create {name}")
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(n) if n as usize == bytes.len()), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// Every tag of MANIFEST reads back with its block of MANIFEST.
fn check_tags(app: &App, store: &Path, manifest: &Manifest) {
    for (name, kind, _) in manifest.refs.iter().filter(|(_, kind, _)| kind == "tag") {
        let got = ref_listing(app, store, name, kind, &|_| {}).unwrap_or_else(|e| panic!("{e}"));
        compare(name, &got, &manifest.blocks[name]).unwrap_or_else(|e| panic!("the tag {name}: {e}"));
    }
}

/// The branch of the fixture (MANIFEST has one).
fn fixture_branch(manifest: &Manifest) -> String {
    manifest.refs.iter().find(|(_, kind, _)| kind == "branch").map(|(name, _, _)| name.clone()).expect("the fixture has a branch")
}

/// A copy of the v2.6.0 store takes a write on its branch with this build: a
/// new file and a changed part of an old file, a clean shutdown with the final
/// commit, and then a read of every ref. This is the open of a branch that
/// reads the table of each pack (the store has no store index), and BOPEN-02:
/// the branch of a store of v2.6.0 opens, writes and commits.
#[test]
fn a_copy_of_the_fixture_takes_a_branch_write() {
    let manifest = Manifest::read().unwrap();
    let branch = fixture_branch(&manifest);
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    write_and_check(&app(&tmp.path().join("local")), &store, &manifest, &branch);
}

/// A user backend: the directory backend, whose parts are wrapped in one
/// `CountingStore` that all connects share (the pattern of
/// `library_commit.rs`).
struct CountingBackend {
    counting: Mutex<Option<Arc<CountingStore>>>,
}

impl CountingBackend {
    /// The counting store of the one store of this backend.
    fn counting(&self) -> Arc<CountingStore> {
        self.counting.lock().unwrap().clone().expect("the store was connected")
    }
}

impl Backend for CountingBackend {
    fn scheme(&self) -> &str {
        ""
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        DirBackend.home_key(at)
    }

    fn connect(&self, at: &Location, home: &Path) -> std::io::Result<Parts> {
        let parts = DirBackend.connect(at, home)?;
        let mut held = self.counting.lock().unwrap();
        let counting = held.get_or_insert_with(|| CountingStore::new(parts.packs.clone(), parts.values.clone())).clone();
        Ok(Parts { packs: counting.clone(), values: counting, scratch: parts.scratch })
    }
}

/// An `App` as [`app`], with `tuning` and a counting backend.
fn counting_app(local: &Path, tuning: Tuning) -> (App, Arc<CountingBackend>) {
    let backend = Arc::new(CountingBackend { counting: Mutex::new(None) });
    let config = Config::builder().local_dir(local).build().unwrap();
    let app = App::builder(config).clock(ManualClock::new() as Arc<dyn Clock>).tuning(tuning).backend(backend.clone()).build().unwrap();
    (app, backend)
}

/// The keys of the store index of the copy `store`: (manifest keys, delta
/// keys). The folder `sindex/` is made by the first key write.
fn index_keys(store: &Path) -> (usize, usize) {
    let Ok(dir) = std::fs::read_dir(store.join("sindex")) else { return (0, 0) };
    let names: Vec<String> = dir.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    (names.iter().filter(|n| n.starts_with("m-")).count(), names.iter().filter(|n| n.starts_with("d-")).count())
}

/// `slicefs gc` on the copy `store` with `app`; its `store index:` line.
fn gc_line(app: &App, store: &Path) -> String {
    let report = gc_report(app, store, &GcOptions::default()).unwrap_or_else(|e| panic!("slicefs gc: {e}"));
    report.lines().find(|l| l.starts_with("store index: ")).unwrap_or_else(|| panic!("no store index line: {report}")).to_owned()
}

/// The counts of the open of the branch `branch` with `BranchLog::open_with`
/// (the open of `mount --branch`), through the counting backend of `app`. The
/// writer is closed after the count.
fn count_branch_open(app: &App, backend: &CountingBackend, store: &Path, branch: &str) -> Counts {
    let engine = slicefs::open::ref_map(app, store)
        .unwrap()
        .list(&[RefKind::Branch])
        .unwrap()
        .into_iter()
        .find(|b| b.name() == Some(branch))
        .map(|b| b.engine_name)
        .expect("the branch is in the list");
    let at = Location::Dir(store.to_path_buf());
    let opened = app.open_store(&at, &OpenMode::bare()).unwrap();
    let home = DirHome::with_ids(&app.journal_dir(&at, None), app.host_ids(&at, None).unwrap());
    let (done, counts) = backend.counting().count(|| BranchLog::open_with(&opened, &engine, &home, &OpenOptions::default()));
    let (writer, log) = done.expect("the open of the branch");
    // The end of the lease, so that the next open of the branch does not wait.
    writer.close().expect("the close of the writer");
    drop(log);
    counts
}

/// A writable mount of the branch `branch` (a lazy open when the store has an
/// index) gives the listing of its tree; the counts of the whole mount.
fn writable_listing(app: &App, backend: &CountingBackend, store: &Path, branch: &str) -> (Vec<String>, Counts) {
    let args = StartArgs { branch: Some(branch.to_string()), commit_interval_secs: 0, ..StartArgs::default() };
    let (got, counts) = backend.counting().count(|| {
        let started = slicefs::mount::start(app, store, &args, None).expect("a writable mount of the branch");
        let got = listing(&started.fs);
        assert!(started.fs.shutdown(), "the shutdown of the mount");
        started.stop();
        got
    });
    (got.unwrap_or_else(|e| panic!("the listing of the branch: {e}")), counts)
}

/// BOPEN-02 and D8: the first `slicefs gc` of this build gives a copy of the
/// v2.6.0 store its store index (one manifest key in `sindex/`, no delta
/// key). Then the branch of MANIFEST opens with no table read and no LIST of
/// the packs, takes a write (a new file and a changed part of an old file)
/// and commits; the commit writes a delta. A writable mount of the branch
/// then reads every file, the new ones through the delta, with no LIST of the
/// packs; the branch and every tag read back.
#[test]
fn the_first_gc_indexes_a_copy_of_the_fixture() {
    let manifest = Manifest::read().unwrap();
    let branch = fixture_branch(&manifest);
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    let (app, backend) = counting_app(&tmp.path().join("local"), Tuning::default());
    assert_eq!(index_keys(&store), (0, 0), "the v2.6.0 store has no store index");

    let line = gc_line(&app, &store);
    eprintln!("fixture first gc: {line}");
    assert!(line.starts_with("store index: built "), "the first gc of this build builds the index: {line}");
    assert_eq!(index_keys(&store), (1, 0), "one manifest key and no delta key");

    let open = count_branch_open(&app, &backend, &store, &branch);
    eprintln!("fixture branch open: {open:?} requests={}", open.requests());
    assert_eq!((open.table_reads, open.pack_lists, open.packs_listed), (0, 0, 0), "a lazy open: {open:?}");

    let want = write_and_check(&app, &store, &manifest, &branch);
    let (manifests, deltas) = index_keys(&store);
    eprintln!("fixture index keys after the write: {manifests} manifest, {deltas} delta");
    assert_eq!(manifests, 1, "a commit writes no manifest");
    assert!(deltas >= 1, "the commit of the write writes a delta");

    let (got, counts) = writable_listing(&app, &backend, &store, &branch);
    eprintln!("fixture lazy mount after the write: {counts:?} requests={}", counts.requests());
    compare(&branch, &got, &want).unwrap_or_else(|e| panic!("the branch through a lazy mount: {e}"));
    assert_eq!((counts.pack_lists, counts.packs_listed), (0, 0), "the delta names the new objects: no full read: {counts:?}");
}

/// BOPEN-02, research C4: a writer with `store_index` off (the seam of a
/// v2.6.0 or v2.7.0 writer, which knows no index) writes a file to the branch
/// of an indexed copy and commits: no delta key. A writer with the index on
/// then opens the branch and reads that file right: the index does not have
/// its objects, so the writer falls back to the full read (a LIST of the
/// packs). A second `slicefs gc` finds the packs that the index does not
/// name and builds a new base (D7, owner answer of 2026-12-20). A writable
/// mount after it reads the branch with no LIST of the packs, and the branch
/// and every tag read back.
#[test]
fn an_old_writer_on_an_indexed_copy_loses_no_data() {
    let manifest = Manifest::read().unwrap();
    let branch = fixture_branch(&manifest);
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    let local = tmp.path().join("local");
    let (app, backend) = counting_app(&local, Tuning::default());
    let line = gc_line(&app, &store);
    assert!(line.starts_with("store index: built "), "{line}");
    assert_eq!(index_keys(&store), (1, 0));

    // The old writer: a new file on the branch, and the final commit.
    let old = counting_app(&local, Tuning { store_index: false, ..Tuning::default() }).0;
    let bytes: Vec<u8> = (0..50_000u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 11) as u8).collect();
    let args = StartArgs { branch: Some(branch.clone()), commit_interval_secs: 0, ..StartArgs::default() };
    let started = slicefs::mount::start(&old, &store, &args, None).expect("a writable mount with the index off");
    write_new(&started.fs, "old-writer.bin", &bytes);
    assert!(started.fs.shutdown(), "the final commit of the old writer");
    started.stop();
    assert_eq!(index_keys(&store), (1, 0), "the old writer writes no delta");

    // A writer with the index on reads the file right, through the fallback.
    let mut want = manifest.blocks[&branch].clone();
    want.push(entry_line("old-writer.bin", &bytes));
    let (got, counts) = writable_listing(&app, &backend, &store, &branch);
    eprintln!("fixture lazy mount after the old writer: {counts:?} requests={}", counts.requests());
    compare(&branch, &got, &want).unwrap_or_else(|e| panic!("the branch after the old writer: {e}"));
    assert!(counts.pack_lists >= 1, "the objects of the old writer are found by the full read: {counts:?}");

    // A second gc builds a new base that names the packs of the old writer,
    // and every ref reads back after it: the branch through a writable mount
    // with no full read, and through a read-only one.
    let line = gc_line(&app, &store);
    eprintln!("fixture second gc: {line}");
    assert!(line.starts_with("store index: built "), "the packs of the old writer make the second gc build: {line}");
    assert_eq!(index_keys(&store), (1, 0), "the new base replaces the old one");
    let open = count_branch_open(&app, &backend, &store, &branch);
    eprintln!("fixture branch open after the second gc: {open:?} requests={}", open.requests());
    assert_eq!((open.table_reads, open.pack_lists, open.packs_listed), (0, 0, 0), "a lazy open: {open:?}");
    let (got, counts) = writable_listing(&app, &backend, &store, &branch);
    eprintln!("fixture lazy mount after the second gc: {counts:?} requests={}", counts.requests());
    compare(&branch, &got, &want).unwrap_or_else(|e| panic!("the branch after the second gc: {e}"));
    assert_eq!((counts.pack_lists, counts.packs_listed), (0, 0), "the new base names the objects of the old writer: {counts:?}");
    // A third gc builds nothing: the base names every pack.
    let line = gc_line(&app, &store);
    eprintln!("fixture third gc: {line}");
    assert_eq!(line, "store index: no build, the index is up to date");
    let got = ref_listing(&app, &store, &branch, "branch", &|_| {}).unwrap_or_else(|e| panic!("{e}"));
    compare(&branch, &got, &want).unwrap_or_else(|e| panic!("the branch after the second gc: {e}"));
    check_tags(&app, &store, &manifest);
}

/// #719: a copy of the v2.6.0 store with a record of a bad copy in `badcopy/`
/// (a pack of the fixture, and an ID that is not in it). This build reads
/// every ref as before, and the record stays as it is.
#[test]
fn a_copy_with_a_record_of_a_bad_copy_reads_as_before() {
    use storage::Values;
    let manifest = Manifest::read().unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("store");
    copy_store(&store);
    let mut packs = BTreeSet::new();
    files(&store, &store.join("pack"), &mut packs);
    let pack = packs.iter().next().and_then(|p| p.rsplit('/').next()).expect("a pack").to_string();
    let key = format!("{pack}-1e{}", "07".repeat(32));
    let d = storage::SharedDir::shared(&store).unwrap();
    d.swap(storage::Space::BadCopy, &key, None, b"").unwrap();
    drop(d);
    let record = std::fs::read(store.join("badcopy").join(&key)).unwrap();
    let app = app(&tmp.path().join("local"));
    for (name, kind, _) in &manifest.refs {
        let got = ref_listing(&app, &store, name, kind, &|_| {}).unwrap_or_else(|e| panic!("{e}"));
        compare(name, &got, &manifest.blocks[name]).unwrap_or_else(|e| panic!("ref {name}: {e}"));
    }
    assert_eq!(std::fs::read(store.join("badcopy").join(&key)).unwrap(), record, "the record stays");
}
