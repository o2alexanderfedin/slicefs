//! Objects that zstd does not make shorter: the engine stores them as they
//! are (kind 0 in the pack table, stored length = raw length) and stores the
//! others as one zstd frame (kind 1). The rule is in
//! `storage_engine::pack::compress`: the frame is used only when it is at
//! least 1/16 shorter than the object. The same writer puts the objects of a
//! directory store and of an S3 store, so these tests on a directory store
//! cover the rule of both.
//!
//! The tests write through the mount code (no FUSE), then check each object
//! in the pack tables, read every file back after a new mount, and run scrub,
//! the collector (with a copy of live objects into new packs) and rehash on
//! the mixed store.
//!
//! `--compression none` (and `off`) turns compression off: every new object
//! is stored raw (kind 0), and so is each page of a new snapshot object.
//! `--compression 0` (or `zstd:0`) is the default level of zstd.
//! [`compression_none_stores_every_new_object_raw`] and the tests after it
//! show this.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chunk_store::ObjectId;
use slicefs_cli::gc::GcOptions;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::{content, gc, rehash, scrub};
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Compression, Loc};
use tempfile::TempDir;

/// Bytes that do not repeat (xorshift), so zstd cannot make them shorter.
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Words of a small alphabet in a seeded order: zstd makes them much shorter,
/// and two seeds give no common chunk.
fn text(seed: u64, n: usize) -> Vec<u8> {
    let words: [&[u8]; 8] = [b"slice ", b"store ", b"chunk ", b"object ", b"engine ", b"pack ", b"hash ", b"zstd "];
    noise(seed, n).iter().flat_map(|b| words[usize::from(*b) % words.len()].iter().copied()).take(n).collect()
}

/// A new empty store in `dir`.
fn new_store(dir: &Path) -> PathBuf {
    let store = dir.join("store");
    slicefs_cli::header::create(&common::app(None), &store).unwrap();
    store
}

/// Start a mount (no FUSE) with the compression `compression` (a bare
/// number is a zstd level).
fn mount(store: &Path, compression: impl Into<Compression>) -> Started {
    let args = StartArgs { compression: compression.into(), ..StartArgs::default() };
    start(&common::app(None), store, &args, None).unwrap()
}

/// A clean unmount: the final commit, then the end of the writer, so that
/// the collector can look at its packs.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// Write `files` in the root directory of a mount with the compression
/// `compression`, commit, and stop the mount.
fn write_files(store: &Path, compression: impl Into<Compression>, files: &[(&str, Vec<u8>)]) {
    let compression = compression.into();
    let started = mount(store, compression);
    assert_eq!(started.fs.content().tuning().compression, compression);
    for (name, bytes) in files {
        let (ino, fh) = started.fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
        for (i, piece) in bytes.chunks(64 << 10).enumerate() {
            started.fs.test_write(fh, (i * (64 << 10)) as u64, piece).unwrap();
        }
        started.fs.test_release(ino, fh).unwrap();
    }
    started.fs.meta().commit().unwrap();
    unmount(started);
}

/// The inode and the size of the file `name` in the root directory.
fn lookup(started: &Started, name: &str) -> (u64, u64) {
    let (ino, attr) = started.fs.test_lookup(1, name).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    (ino, attr.size)
}

/// Read each of `files` through a new mount and compare the bytes.
fn read_back(store: &Path, files: &[(&str, Vec<u8>)]) {
    let started = mount(store, content::DEFAULT_COMPRESSION);
    for (name, want) in files {
        let (ino, size) = lookup(&started, name);
        assert_eq!(size, want.len() as u64, "{name}: the size");
        let mut got = Vec::new();
        while (got.len() as u64) < size {
            let n = (size - got.len() as u64).min(1 << 20) as u32;
            got.extend(started.fs.test_read(ino, got.len() as u64, n).unwrap());
        }
        assert!(got == *want, "{name}: the bytes read back are not the bytes written");
    }
    unmount(started);
}

/// The data objects (chunks, not manifest nodes) of each of `names`.
fn data_objects(store: &Path, names: &[&str]) -> BTreeMap<String, Vec<ObjectId>> {
    let started = mount(store, content::DEFAULT_COMPRESSION);
    let cs = std::sync::Arc::clone(started.fs.content());
    let mut out = BTreeMap::new();
    for name in names {
        let (ino, _) = lookup(&started, name);
        let mut ids = Vec::new();
        for key in started.fs.meta().get_manifest(ino).unwrap() {
            for id in chunk_store::file::file_objects(&cs, metadata::store_io::to_id(&key)).unwrap() {
                let bytes = cs.read(&id).unwrap();
                if chunk_store::file::sfm_refs(&bytes).is_err() {
                    ids.push(id);
                }
            }
        }
        assert!(!ids.is_empty(), "{name} has data objects");
        out.insert((*name).to_owned(), ids);
    }
    drop(cs);
    unmount(started);
    out
}

/// Each object of the store: its pack (by key) and its place in the pack.
fn places(store: &Path) -> BTreeMap<ObjectId, (String, Loc)> {
    let engine = chunk_store::engine::dir_store(store).unwrap();
    let mut names = Vec::new();
    engine
        .packs
        .each(&mut |l| {
            names.push(l.name);
            Ok(())
        })
        .unwrap();
    let mut out = BTreeMap::new();
    for name in names {
        let table = storage_engine::read_table(&*engine.packs, name).unwrap();
        for (id, loc) in table.entries {
            out.insert(id, (name.key.to_string(), loc));
        }
    }
    out
}

/// Kind 0 is the raw bytes (stored = raw); kind 1 is one zstd frame that is
/// shorter than the object.
fn check_kind(name: &str, id: &ObjectId, loc: &Loc, kind: u8) {
    assert_eq!(loc.kind, kind, "{name}: object {} has kind {}, not {kind}", id.to_hex(), loc.kind);
    match kind {
        0 => assert_eq!(loc.stored, loc.raw, "{name}: a raw object is stored with its own length"),
        _ => assert!(loc.stored < loc.raw, "{name}: a zstd frame is shorter than the object ({} of {})", loc.stored, loc.raw),
    }
}

/// Text objects shorter than this are not checked for kind 1: a frame of a
/// very short tail chunk can fail the 1/16 rule. Their kind still matches
/// their lengths.
const TEXT_FLOOR: u32 = 256;

/// Check that the data objects of `files` have the kind their name says
/// (`noise*`: 0, `text*`: 1), and give the packs that hold each kind.
fn check_kinds(store: &Path, names: &[&str]) -> (Vec<String>, Vec<String>) {
    let all = places(store);
    let (mut raw, mut zstd) = (Vec::new(), Vec::new());
    for (name, ids) in data_objects(store, names) {
        let kind = u8::from(!name.starts_with("noise"));
        for id in &ids {
            let (pack, loc) = all.get(id).unwrap_or_else(|| panic!("{name}: object {} is in no pack table", id.to_hex()));
            let kind = if kind == 1 && loc.raw < TEXT_FLOOR { loc.kind } else { kind };
            check_kind(&name, id, loc, kind);
            if kind == 0 { raw.push(pack.clone()) } else { zstd.push(pack.clone()) }
        }
    }
    (raw, zstd)
}

/// The files of the tests: each size class (below 4 KiB: a small pack; 8 KiB
/// chunks: an ordinary pack), raw and compressed.
fn files(seed: u64) -> Vec<(String, Vec<u8>)> {
    vec![
        (format!("noise-{seed}.bin"), noise(seed, 300 << 10)),
        (format!("text-{seed}.txt"), text(seed + 1, 300 << 10)),
        (format!("noise-small-{seed}.bin"), noise(seed + 2, 3000)),
        (format!("text-small-{seed}.txt"), text(seed + 3, 3000)),
    ]
}

fn as_refs(files: &[(String, Vec<u8>)]) -> Vec<(&str, Vec<u8>)> {
    files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect()
}

/// Raw and zstd objects are in the same packs, have the right kind, and
/// read back byte for byte after a new mount. A second mount at another
/// level adds to the same store, and all files read back.
#[test]
fn raw_and_zstd_objects_share_packs_and_read_back() {
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let first = files(10);
    let first = as_refs(&first);
    write_files(&store, 1, &first);

    let names: Vec<&str> = first.iter().map(|(n, _)| *n).collect();
    let (raw, zstd) = check_kinds(&store, &names);
    let shared: Vec<&String> = raw.iter().filter(|p| zstd.contains(p)).collect();
    assert!(!shared.is_empty(), "a pack holds raw and zstd objects: raw in {raw:?}, zstd in {zstd:?}");
    read_back(&store, &first);

    // A mount at level 19 writes more; all files read back, old and new.
    let second = files(20);
    let second = as_refs(&second);
    write_files(&store, 19, &second);
    let all: Vec<(&str, Vec<u8>)> = first.iter().chain(&second).cloned().collect();
    let names: Vec<&str> = all.iter().map(|(n, _)| *n).collect();
    check_kinds(&store, &names);
    read_back(&store, &all);
}

/// Scrub reads every object of a mixed store and finds no damage. A damaged
/// raw object and a damaged zstd frame are both found.
#[test]
fn scrub_checks_raw_and_zstd_objects() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let f = files(30);
    let f = as_refs(&f);
    write_files(&store, content::DEFAULT_COMPRESSION, &f);
    let report = scrub::scrub(&app, &store, false).unwrap();
    assert_eq!(report.status, "clean", "{:?}", report.errors);

    let ids = data_objects(&store, &["noise-30.bin", "text-30.txt"]);
    for (name, list) in &ids {
        let (pack, good) = common::damage_object(&store, &list[0]);
        let report = scrub::scrub(&app, &store, false).unwrap();
        assert_eq!(report.status, "damaged", "{name}: scrub finds a damaged object");
        let files: Vec<&str> = report.damaged.iter().flat_map(|d| d.files.iter().map(|f| f.path.as_str())).collect();
        assert!(files.iter().any(|f| f.ends_with(name.as_str())), "{name}: scrub names the file: {files:?}");
        std::fs::write(&pack, good).unwrap();
    }
    assert_eq!(scrub::scrub(&app, &store, false).unwrap().status, "clean");
}

/// The collector copies the live objects of a pack with many dead bytes into
/// a new pack. A raw object stays raw and a zstd object stays zstd, in the
/// new pack, and every live file reads back.
#[test]
fn the_collector_copies_raw_and_zstd_objects_as_they_are() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let live = files(40);
    let live = as_refs(&live);
    // Dead data of both kinds, 4 times the live data: the packs that hold it
    // have more than 1/5 dead bytes, so the collector copies out of them.
    let dead = [("dead-noise.bin", noise(50, 1200 << 10)), ("dead-text.txt", text(51, 1200 << 10))];
    let all: Vec<(&str, Vec<u8>)> = live.iter().cloned().chain(dead.iter().map(|(n, b)| (*n, b.clone()))).collect();
    write_files(&store, content::DEFAULT_COMPRESSION, &all);
    let names: Vec<&str> = live.iter().map(|(n, _)| *n).collect();
    let before = places(&store);
    check_kinds(&store, &names);

    let started = mount(&store, content::DEFAULT_COMPRESSION);
    for (name, _) in &dead {
        assert!(matches!(slicefs_cli::handlers::handle_unlink(&started.fs, 1, name), slicefs_cli::handlers::EmptyResult::Ok), "unlink {name}");
    }
    started.fs.meta().commit().unwrap();
    unmount(started);

    let report = gc::gc_report(&app, &store, &GcOptions::default()).unwrap();
    let copied: u64 = report
        .lines()
        .filter_map(|l| l.strip_prefix("gc: "))
        .filter_map(|l| l.split("copied ").nth(1)?.split(' ').next()?.parse::<u64>().ok())
        .sum();
    assert!(copied > 0, "the collector copied live objects: {report}");

    // Each live object is in the table of a new pack now, with its kind.
    let after = places(&store);
    let (mut moved_raw, mut moved_zstd) = (0, 0);
    for (name, ids) in data_objects(&store, &names) {
        let kind = u8::from(!name.starts_with("noise"));
        for id in &ids {
            let (pack, loc) = &after[id];
            let kind = if kind == 1 && loc.raw < TEXT_FLOOR { loc.kind } else { kind };
            check_kind(&name, id, loc, kind);
            if before[id].0 != *pack {
                if kind == 0 { moved_raw += 1 } else { moved_zstd += 1 }
            }
        }
    }
    assert!(moved_raw > 0 && moved_zstd > 0, "raw objects moved: {moved_raw}, zstd objects moved: {moved_zstd}; {report}");
    read_back(&store, &live);
    assert_eq!(scrub::scrub(&app, &store, false).unwrap().status, "clean");
}

/// Rehash reads raw and zstd objects of the source and writes a copy with
/// another hash. The copy has both kinds and reads back.
#[test]
fn rehash_copies_a_store_of_raw_and_zstd_objects() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let f = files(60);
    let f = as_refs(&f);
    write_files(&store, content::DEFAULT_COMPRESSION, &f);
    let copy = dir.path().join("copy");
    rehash::run_rehash(&app, &store, Some(&copy), Some("sha256"), None, false).unwrap();

    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    let (raw, zstd) = check_kinds(&copy, &names);
    assert!(!raw.is_empty() && !zstd.is_empty());
    read_back(&copy, &f);
    assert_eq!(scrub::scrub(&app, &copy, false).unwrap().status, "clean");
}

/// The large class: with a 1/4/16 MiB profile, a chunk of 1 MiB or more gets
/// a pack of its own (one entry), and a chunk above 1 MiB goes through the
/// shared buffer of big objects (`storage_engine::BIG_OBJECT`). Raw and zstd
/// chunks of this class have the right kind and read back.
#[test]
fn large_raw_and_zstd_objects_have_packs_of_their_own() {
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let profile = content::parse_chunk_profile("1024/4096/16384").unwrap();
    slicefs_cli::header::create_settings(&common::app(None), &store, &chunk_store::Blake3_256, profile, None).unwrap();
    let f = vec![("noise-big.bin", noise(80, 9 << 20)), ("text-big.txt", text(81, 9 << 20))];
    write_files(&store, content::DEFAULT_COMPRESSION, &f);
    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    check_kinds(&store, &names);

    // Each data object of 1 MiB or more is the one entry of its pack.
    let all = places(&store);
    let mut per_pack: BTreeMap<String, usize> = BTreeMap::new();
    for (pack, _) in all.values() {
        *per_pack.entry(pack.clone()).or_default() += 1;
    }
    let mut big = [0, 0];
    for ids in data_objects(&store, &names).values() {
        for id in ids {
            let (pack, loc) = &all[id];
            if loc.raw >= 1 << 20 {
                assert_eq!(per_pack[pack], 1, "a large object has a pack of its own");
                big[usize::from(loc.kind)] += 1;
            }
        }
    }
    assert!(big[0] > 0 && big[1] > 0, "large raw objects: {}, large zstd objects: {}", big[0], big[1]);
    read_back(&store, &f);
}

/// Check that every data object of `names` is raw (kind 0, stored = raw).
fn check_all_raw(store: &Path, names: &[&str]) {
    let all = places(store);
    for (name, ids) in data_objects(store, names) {
        for id in &ids {
            let (_, loc) = all.get(id).unwrap_or_else(|| panic!("{name}: object {} is in no pack table", id.to_hex()));
            check_kind(&name, id, loc, 0);
        }
    }
}

/// `--compression none` stores every new object raw: text too, in the small
/// and the ordinary class, and in the large class of a 1/4/16 MiB profile
/// (each large object still has a pack of its own). All files read back
/// after a new mount.
#[test]
fn compression_none_stores_every_new_object_raw() {
    assert_eq!(content::parse_compression("none"), Ok(Compression::None));
    assert_eq!(content::parse_compression("off"), Ok(Compression::None));
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let f = files(70);
    let f = as_refs(&f);
    write_files(&store, Compression::None, &f);
    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    check_all_raw(&store, &names);
    read_back(&store, &f);

    let big = dir.path().join("big");
    let profile = content::parse_chunk_profile("1024/4096/16384").unwrap();
    slicefs_cli::header::create_settings(&common::app(None), &big, &chunk_store::Blake3_256, profile, None).unwrap();
    let f = vec![("noise-big.bin", noise(71, 3 << 20)), ("text-big.txt", text(72, 3 << 20))];
    write_files(&big, Compression::None, &f);
    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    check_all_raw(&big, &names);
    let all = places(&big);
    let mut per_pack: BTreeMap<String, usize> = BTreeMap::new();
    for (pack, _) in all.values() {
        *per_pack.entry(pack.clone()).or_default() += 1;
    }
    let mut large = 0;
    for ids in data_objects(&big, &names).values() {
        for id in ids {
            let (pack, loc) = &all[id];
            if loc.raw >= 1 << 20 {
                assert_eq!(per_pack[pack], 1, "a large object has a pack of its own");
                large += 1;
            }
        }
    }
    assert!(large > 0, "the files have large objects");
    read_back(&big, &f);
}

/// `--compression 0` (and `zstd:0`) is the default level of zstd: text is
/// stored as zstd frames, and only data that zstd cannot make shorter is raw.
#[test]
fn compression_0_is_the_zstd_default_level() {
    assert_eq!(content::parse_compression("0"), Ok(Compression::Zstd(0)));
    assert_eq!(content::parse_compression("zstd:0"), Ok(Compression::Zstd(0)));
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let f = files(75);
    let f = as_refs(&f);
    write_files(&store, 0, &f);
    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    let (raw, zstd) = check_kinds(&store, &names);
    assert!(!raw.is_empty() && !zstd.is_empty());
    read_back(&store, &f);
}

/// A store with zstd data from an earlier mount and raw data from a mount
/// with `none`: each object keeps its kind, all files read back, scrub finds
/// no damage, the collector copies keep the kind, and rehash writes the
/// copy with its own `--compression` (raw with `none`, zstd by default).
#[test]
fn raw_data_after_zstd_data_in_one_store() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = new_store(dir.path());
    let old = files(80);
    let old = as_refs(&old);
    write_files(&store, content::DEFAULT_COMPRESSION, &old);
    // New data with `none`, and dead text that makes the collector copy.
    let new = files(90);
    let new = as_refs(&new);
    let dead = ("dead-text.txt", text(95, 1200 << 10));
    let with_dead: Vec<(&str, Vec<u8>)> = new.iter().cloned().chain([dead.clone()]).collect();
    write_files(&store, Compression::None, &with_dead);
    let old_names: Vec<&str> = old.iter().map(|(n, _)| *n).collect();
    let new_names: Vec<&str> = new.iter().map(|(n, _)| *n).collect();
    let all: Vec<(&str, Vec<u8>)> = old.iter().chain(&new).cloned().collect();
    let (_, zstd) = check_kinds(&store, &old_names);
    assert!(!zstd.is_empty(), "the old text is zstd");
    check_all_raw(&store, &new_names);
    read_back(&store, &all);
    assert_eq!(scrub::scrub(&app, &store, false).unwrap().status, "clean");

    // The collector copies the live objects of the packs of the dead text.
    let before = places(&store);
    let started = mount(&store, Compression::None);
    assert!(matches!(slicefs_cli::handlers::handle_unlink(&started.fs, 1, dead.0), slicefs_cli::handlers::EmptyResult::Ok));
    started.fs.meta().commit().unwrap();
    unmount(started);
    let report = gc::gc_report(&app, &store, &GcOptions::default()).unwrap();
    let after = places(&store);
    let moved = data_objects(&store, &new_names).values().flatten().filter(|id| before[*id].0 != after[*id].0).count();
    assert!(moved > 0, "the collector moved raw objects: {report}");
    check_kinds(&store, &old_names);
    check_all_raw(&store, &new_names);
    read_back(&store, &all);
    assert_eq!(scrub::scrub(&app, &store, false).unwrap().status, "clean");

    // Rehash with `none`: every data object of the copy is raw.
    let raw_copy = dir.path().join("raw-copy");
    let args = rehash::RehashArgs { compression: Some(Compression::None), ..rehash::RehashArgs::new(&store, Some(&raw_copy), Some("sha256"), false) };
    rehash::run_rehash_with(&app, &args).unwrap();
    let names: Vec<&str> = old_names.iter().chain(&new_names).copied().collect();
    check_all_raw(&raw_copy, &names);
    read_back(&raw_copy, &all);
    assert_eq!(scrub::scrub(&app, &raw_copy, false).unwrap().status, "clean");

    // Rehash with no `--compression`: zstd:3, so the raw text of `none` is zstd now.
    let zstd_copy = dir.path().join("zstd-copy");
    rehash::run_rehash(&app, &store, Some(&zstd_copy), Some("sha256"), None, false).unwrap();
    let (raw, zstd) = check_kinds(&zstd_copy, &names);
    assert!(!raw.is_empty() && !zstd.is_empty());
    read_back(&zstd_copy, &all);
}

/// The pages of the snapshot objects (role 0) of `store`: (raw, zstd). A
/// part with index pages (two levels) is not looked at: these stores are
/// small.
fn snapshot_pages(store: &Path) -> (usize, usize) {
    use storage_engine::snapshot::{INDEX_ENTRY, TAIL};
    let (mut raw, mut zstd) = (0, 0);
    let mut found = 0;
    let mut dirs = vec![store.join("snap")];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let b = std::fs::read(&path).unwrap();
            // The head: magic 8, format u32, hash tag u8, role u8.
            if b.len() < TAIL || &b[..8] != b"slfssnap" || b[13] != 0 {
                continue;
            }
            found += 1;
            let tail = &b[b.len() - TAIL..];
            let at = |i: usize| u64::from_le_bytes(tail[i..i + 8].try_into().unwrap()) as usize;
            for part in 0..3 {
                let s = part * 33;
                let (off, len, levels) = (at(s + 16), at(s + 24), tail[s + 32]);
                assert_eq!(levels, 1, "{}: a small store has one level", path.display());
                for e in b[off..off + len].chunks(INDEX_ENTRY) {
                    let n = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap());
                    let (stored, full) = (n(33 + 8), n(33 + 12));
                    if stored == full { raw += 1 } else { assert!(stored < full); zstd += 1 }
                }
            }
        }
    }
    assert!(found > 0, "{} has a snapshot object", store.display());
    (raw, zstd)
}

/// Every object in the packs of `store` is raw, but the store header (the
/// tag `sys/format`): the header is written when the store is made, with the
/// engine default (zstd level 1), before the compression of a command is
/// used.
fn all_entries_raw(store: &Path) {
    let header = chunk_store::engine::dir_store(store).unwrap().tag(slicefs_cli::header::FORMAT_TAG).unwrap().root;
    let all = places(store);
    assert!(all.len() > 1);
    for (id, (pack, loc)) in all.iter().filter(|(id, _)| **id != header) {
        check_kind(pack, id, loc, 0);
    }
}

/// Runs the `slicefs` binary; it must work.
fn slicefs(args: &[&std::ffi::OsStr]) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().unwrap();
    assert!(out.status.success(), "slicefs {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// `slicefs seed --compression none` and `slicefs import --compression none`
/// into new stores: every object in the packs is raw (the file data, the
/// metadata nodes, the commit), and each page of the snapshot object is raw.
/// The same seed without the flag gives zstd objects and zstd pages. The
/// seeded files read back. A tag of `root clone` (no `--compression`) gets
/// zstd pages.
#[test]
fn seed_and_import_with_compression_none_store_only_raw_objects_and_pages() {
    use std::ffi::OsStr;
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    let f = vec![("text.txt", text(100, 200 << 10)), ("small.txt", text(101, 2000)), ("noise.bin", noise(102, 50 << 10))];
    for (name, bytes) in &f {
        std::fs::write(src.join(name), bytes).unwrap();
        std::fs::write(src.join("sub").join(name), bytes).unwrap();
    }

    let raw_store = dir.path().join("raw");
    slicefs(&[OsStr::new("seed"), OsStr::new("--compression"), OsStr::new("none"), raw_store.as_os_str(), src.as_os_str()]);
    all_entries_raw(&raw_store);
    let (raw, zstd) = snapshot_pages(&raw_store);
    assert!(raw > 0 && zstd == 0, "pages of a seed with none: {raw} raw, {zstd} zstd");
    read_back(&raw_store, &f);
    // `root clone --kind tag` has no `--compression`: the snapshot object of
    // the new tag uses zstd (the documented default of the `root` commands).
    slicefs(&[OsStr::new("root"), OsStr::new("clone"), raw_store.as_os_str(), OsStr::new(&common::branch()), OsStr::new("--kind"), OsStr::new("tag"), OsStr::new("--name"), OsStr::new("t")]);
    assert!(snapshot_pages(&raw_store).1 > 0, "the tag of root clone has zstd pages");

    let zstd_store = dir.path().join("zstd");
    slicefs(&[OsStr::new("seed"), zstd_store.as_os_str(), src.as_os_str()]);
    let names: Vec<&str> = f.iter().map(|(n, _)| *n).collect();
    let (_, zstd_packs) = check_kinds(&zstd_store, &names);
    assert!(!zstd_packs.is_empty(), "a seed with no flag stores zstd objects");
    assert!(snapshot_pages(&zstd_store).1 > 0, "a seed with no flag has zstd pages");

    // An import goes through the lean writer of a new tag.
    let tar = dir.path().join("in.tar");
    let run = std::process::Command::new("tar").env("COPYFILE_DISABLE", "1").arg("-cf").arg(&tar).arg("-C").arg(&src).arg(".").output().unwrap();
    assert!(run.status.success(), "tar: {}", String::from_utf8_lossy(&run.stderr));
    let imported = dir.path().join("imported");
    slicefs(&[OsStr::new("import"), OsStr::new("--compression"), OsStr::new("off"), imported.as_os_str(), tar.as_os_str()]);
    all_entries_raw(&imported);
    let (raw, zstd) = snapshot_pages(&imported);
    assert!(raw > 0 && zstd == 0, "pages of an import with off: {raw} raw, {zstd} zstd");
}
