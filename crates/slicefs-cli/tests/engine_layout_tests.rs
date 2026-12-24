//! The layout of a store on the engine (phase 41, plan 41-12): a new store has
//! the engine spaces and none of the old chunk-store files; FORMAT 10 has the
//! incompat flag `engine`; the hash and the chunk profile of the store reach
//! the front; a directory with a FORMAT file (an older store) is refused by its
//! number. The header of a store is the object under the tag `sys/format`.

pub mod common;

use std::path::Path;

use chunk_store::{ChunkProfile, ObjectHasher, ObjectId};
use slicefs_cli::header::{self, FORMAT_FILE};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::{content, gc, rehash, scrub, seed, stats};
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// A source tree of a few files, some in a directory, some with many chunks.
fn source(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let src = dir.join("src");
    std::fs::create_dir_all(src.join("sub/deep")).unwrap();
    let files = vec![
        ("a.txt".to_string(), b"hello".to_vec()),
        ("empty".to_string(), Vec::new()),
        ("sub/b.bin".to_string(), data(1, 300_000)),
        ("sub/deep/c.bin".to_string(), data(2, 1_500_000)),
    ];
    for (name, bytes) in &files {
        std::fs::write(src.join(name), bytes).unwrap();
    }
    files
}

/// A seeded byte stream (xorshift), so a test has the same bytes every run.
fn data(seed: u64, n: usize) -> Vec<u8> {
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

fn names(files: &[(String, Vec<u8>)]) -> Vec<String> {
    files.iter().map(|(n, _)| n.clone()).collect()
}

/// Read the files of the store as a mount does, with no FUSE: start the mount
/// code, look each path up, read it, stop.
fn read_all(store: &Path, paths: &[String]) -> Vec<Vec<u8>> {
    let app = common::app(None);
    let started = start(&app, store, &StartArgs::default(), None).unwrap();
    let out = paths
        .iter()
        .map(|p| {
            let (ino, size) = lookup(&started, p);
            let mut got = Vec::new();
            while (got.len() as u64) < size {
                let n = (size - got.len() as u64).min(1 << 20) as u32;
                got.extend(started.fs.test_read(ino, got.len() as u64, n).unwrap());
            }
            got
        })
        .collect();
    started.stop();
    out
}

/// The inode and the size of the file at `path` of a started mount.
fn lookup(started: &slicefs_cli::mount::Started, path: &str) -> (u64, u64) {
    let mut ino = 1;
    let mut size = 0;
    for part in path.split('/') {
        let (i, attr) = started.fs.test_lookup(ino, part).unwrap_or_else(|e| panic!("{path}: {e:?}"));
        (ino, size) = (i, attr.size);
    }
    (ino, size)
}

/// The text of the header of `store` (the tag `sys/format`).
fn format_text(store: &Path) -> String {
    common::header_text(store)
}

#[test]
fn a_new_store_has_engine_spaces_and_no_old_files() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let files = source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();

    assert!(store.join("pack").is_dir(), "pack/ exists");
    for old in ["packs", "index", "MANIFEST", "TRUST", "gc-tmp", "idx-tmp"] {
        assert!(!store.join(old).exists(), "a new store has no {old}");
    }
    // The engine has files in pack/, and the head is a commit of the branch of
    // this host (branch/), not a segment file.
    assert!(!common::pack_state(&store).is_empty(), "pack/ holds the objects");
    let branch = slicefs_cli::host::default_branch().unwrap();
    assert!(store.join("branch").join(&branch).is_file(), "the store has the branch {branch}");
    assert!(!store.join("segments").exists(), "no segments/: the head is in the engine");
    assert!(!store.join(FORMAT_FILE).exists(), "the header is in the tag sys/format, not in a file");

    // The offline read (the path of a mount, with no FUSE) gives every file.
    let got = read_all(&store, &names(&files));
    for ((name, want), got) in files.iter().zip(&got) {
        assert!(got == want, "{name}: {} bytes read, {} written", got.len(), want.len());
    }
    // Reading the store makes no old-format file either.
    for old in ["packs", "index", "MANIFEST", "TRUST", FORMAT_FILE] {
        assert!(!store.join(old).exists(), "a read made {old}");
    }
}

#[test]
fn a_new_store_says_format_11_with_the_engine_flag() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let text = format_text(&store);
    assert!(text.starts_with("slicefs-store 11 "), "{text}");
    let flag = format!("incompat {} {}", header::ENGINE_FLAG, header::ENGINE_RELEASE);
    assert!(text.lines().any(|l| l == flag), "no line {flag:?} in {text}");
    assert_eq!(header::FORMAT_NUMBER, 11);
    let h = header::parse(&store, &text).unwrap();
    assert_eq!((h.format, h.hash()), (11, Some("blake3-256")));
}

/// The ids of the objects of a file.
fn file_ids(store: &Path, path: &str) -> Vec<ObjectId> {
    let app = common::app(None);
    let started = start(&app, store, &StartArgs::default(), None).unwrap();
    let (ino, _) = lookup(&started, path);
    let cs = std::sync::Arc::clone(started.fs.content());
    let mut ids = Vec::new();
    for key in started.fs.meta().get_manifest(ino).unwrap() {
        ids.extend(chunk_store::file::file_objects(&cs, metadata::store_io::to_id(&key)).unwrap());
    }
    started.stop();
    ids
}

#[test]
fn a_sha256_store_with_16mib_chunks_round_trips() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    // 100 MiB of bytes that do not compress, so the chunks are big.
    let big = data(7, 100 << 20);
    std::fs::write(src.join("big.bin"), &big).unwrap();
    let store = dir.path().join("store");
    let profile = ChunkProfile::new(1 << 20, 4 << 20, 16 << 20).unwrap();
    slicefs_cli::test_flow::create_seed_clone_with(&app, &store, &src, "base", Some("sha256"), Some(profile)).unwrap();

    let text = format_text(&store);
    assert!(text.lines().any(|l| l == "hash sha256"), "{text}");
    assert!(text.lines().any(|l| l == "chunks 1048576 4194304 16777216"), "{text}");

    let got = read_all(&store, &["big.bin".to_string()]);
    assert!(got[0] == big, "the 100 MiB file reads back");

    let ids = file_ids(&store, "big.bin");
    assert!(ids.len() >= 4, "{} objects", ids.len());
    let sha = chunk_store::hash::Sha256.tag();
    assert!(ids.iter().all(|id| id.tag() == sha), "every id of the file has the SHA-256 tag");
    // The store cut big chunks: the 4/8/32 KiB profile would make about
    // 12,800 objects for 100 MiB.
    assert!(ids.len() < 400, "{} objects for 100 MiB", ids.len());
}

/// A directory that holds a FORMAT file of the number `n` and nothing else.
fn old_store(n: u32) -> TempDir {
    let dir = TempDir::new().unwrap();
    let text = format!("slicefs-store {n} (an older store)\nnode 000102030405060708090a0b0c0d0e0f\nincompat refs v2.5\nhash blake3-256\n");
    std::fs::write(dir.path().join(FORMAT_FILE), text).unwrap();
    dir
}

/// Every command that opens a store, as (name, error text or None).
fn open_commands(store: &Path, scratch: &Path) -> Vec<(&'static str, Option<String>)> {
    let app = common::app(None);
    let e = |r: Result<(), Box<dyn std::error::Error>>| r.err().map(|e| e.to_string());
    let io = |r: std::io::Result<content::Content>| r.err().map(|e| e.to_string());
    vec![
        ("open::open", io(slicefs_cli::open::open(&app, store))),
        ("open::open_read_only", io(slicefs_cli::open::open_read_only(&app, store))),
        ("mount start", start(&app, store, &StartArgs::default(), None).err().map(|e| e.to_string())),
        ("scrub", e(scrub::run_scrub(&app, store, false))),
        ("stats", stats::store_stats(&app, store).err().map(|e| e.to_string())),
        ("gc", gc::gc_report(&app, store, &gc::GcOptions::default()).err().map(|e| e.to_string())),
        ("seed", e(seed::run_seed_opts(&app, store, scratch, &seed::SeedOptions { name: "x".to_owned(), ..seed::SeedOptions::default() }).map(drop))),
        ("rehash", rehash::run_rehash(&app, store, Some(&scratch.join("copy")), Some("sha256"), None, false).err().map(|e| e.to_string())),
    ]
}

#[test]
fn a_format_9_store_is_refused_by_number() {
    let app = common::app(None);
    // Every FORMAT file is refused, also one that says 10: this SliceFS keeps
    // the header in the engine, so such a directory is not a store of it.
    for n in [4, 7, 9, 10, 11] {
        let dir = old_store(n);
        let scratch = TempDir::new().unwrap();
        let before = std::fs::read_to_string(dir.path().join(FORMAT_FILE)).unwrap();
        for (name, err) in open_commands(dir.path(), scratch.path()) {
            let err = err.unwrap_or_else(|| panic!("format {n}: {name} opened the store"));
            assert!(err.contains(&format!("store format {n} in a FORMAT file is not supported")), "format {n}: {name}: {err}");
            assert!(err.contains("no migration tool exists"), "format {n}: {name}: {err}");
        }
        assert_eq!(std::fs::read_to_string(dir.path().join(FORMAT_FILE)).unwrap(), before, "a refusal does not change the file");
        assert!(!dir.path().join("pack").exists(), "format {n}: a refusal makes no engine space");
    }
    // A header in the tag with a newer number has its own text.
    let dir = TempDir::new().unwrap();
    common::make_header(dir.path(), "slicefs-store 12 (x)\nany other layout\n");
    let err = slicefs_cli::open::open(&app, dir.path()).err().expect("refused").to_string();
    assert!(err.contains("newer SliceFS") && err.contains("store format 12"), "{err}");
    // And an older number in the tag is refused with the number.
    let dir = TempDir::new().unwrap();
    common::make_header(dir.path(), "slicefs-store 9 (x)\nany other layout\n");
    let err = slicefs_cli::open::open(&app, dir.path()).err().expect("refused").to_string();
    assert!(err.contains("store format 9 is not supported") && err.contains("no migration tool"), "{err}");
}

/// A seed never makes a store (CLI-03): at a path with no store it is
/// refused with the advice to run `store create`, and nothing is made at the
/// path. (At a FORMAT file it gives the FORMAT text, as every command of
/// [`open_commands`] does.)
#[test]
fn a_seed_at_a_path_with_no_store_makes_nothing() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    let opts = seed::SeedOptions { name: "x".to_owned(), ..seed::SeedOptions::default() };
    let err = seed::run_seed_opts(&app, &store, &dir.path().join("src"), &opts).unwrap_err().to_string();
    assert_eq!(err, format!("no store at {0}; run slicefs store create {0}", store.display()));
    assert!(!store.exists(), "a refused seed makes nothing at the path");
}

/// A store whose header has the unknown hash or the profile above 16 MiB.
#[test]
fn an_unknown_hash_and_a_profile_above_16mib_are_refused_with_their_name() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let good = format_text(&store);

    // An unknown hash: every open names it. (The header is made with another
    // hash for its id, so the `hash` line does not name the hash of the id.)
    let unknown = TempDir::new().unwrap();
    common::make_header(unknown.path(), &good.replace("hash blake3-256", "hash md5-fast"));
    for (name, err) in [
        ("open::open", slicefs_cli::open::open(&app, unknown.path()).err().map(|e| e.to_string())),
        ("open::open_read_only", slicefs_cli::open::open_read_only(&app, unknown.path()).err().map(|e| e.to_string())),
        ("mount start", start(&app, unknown.path(), &StartArgs::default(), None).err().map(|e| e.to_string())),
    ] {
        let err = err.unwrap_or_else(|| panic!("{name}: an unknown hash opened"));
        assert!(err.contains("md5-fast"), "{name}: {err}");
    }

    // A profile with a max chunk of 32 MiB: the header line is refused.
    let flag = format!("ro_compat {} {}\n", header::CHUNK_PROFILE_FLAG, header::CHUNK_PROFILE_RELEASE);
    let big = TempDir::new().unwrap();
    common::make_header(big.path(), &format!("{good}chunks 1048576 4194304 33554432\n{flag}"));
    for (name, err) in [
        ("open::open", slicefs_cli::open::open(&app, big.path()).err().map(|e| e.to_string())),
        ("mount start", start(&app, big.path(), &StartArgs::default(), None).err().map(|e| e.to_string())),
    ] {
        let err = err.unwrap_or_else(|| panic!("{name}: a 32 MiB profile opened"));
        assert!(err.contains("bad chunks line") && err.contains("33554432"), "{name}: {err}");
    }
    // The largest profile that is allowed (max 16 MiB) opens.
    let ok = TempDir::new().unwrap();
    common::make_header(ok.path(), &format!("{good}chunks 1048576 4194304 16777216\n{flag}"));
    assert_eq!(slicefs_cli::open::open(&app, ok.path()).unwrap().profile().max(), 16 << 20);
}

#[test]
fn a_hash_option_that_differs_from_the_store_is_refused_and_names_rehash() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let before = format_text(&store);
    let err = content::select_hash(&app, &store, Some("sha256")).unwrap_err().to_string();
    assert!(err.contains("has the hash blake3-256") && err.contains("slicefs rehash --to sha256"), "{err}");
    let args = StartArgs { hash: Some("sha256".to_string()), ..StartArgs::default() };
    let err = start(&app, &store, &args, None).err().expect("a mount with another hash is refused").to_string();
    assert!(err.contains("slicefs rehash --to sha256"), "{err}");
    assert_eq!(format_text(&store), before, "a refusal does not change the header");
    // The same hash is accepted.
    content::select_hash(&app, &store, Some("blake3-256")).unwrap();
}

/// Write 2 MB of text-like bytes through a mount that uses the zstd level
/// `level`, and give the growth of `pack/` in bytes.
fn pack_growth_at_level(level: i32) -> u64 {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let size = |s: &Path| common::pack_state(s).iter().map(|(_, n)| n).sum::<u64>();
    let before = size(&store);
    // Words of a small alphabet in a random order: zstd finds more of the
    // structure at a high level.
    let words: [&[u8]; 8] = [b"slice ", b"store ", b"chunk ", b"object ", b"engine ", b"pack ", b"hash ", b"zstd "];
    let text: Vec<u8> = data(5, 600_000).iter().flat_map(|b| words[usize::from(*b) % words.len()].iter().copied()).take(2_000_000).collect();
    let args = StartArgs { zstd_level: level, ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    // The level is the one of the open: the front did not open its writer
    // again to change it (the tuning of the front keeps the level it was
    // opened with).
    assert_eq!(started.fs.content().tuning().zstd_level, level);
    let (ino, fh) = started.fs.test_create(1, "text.txt", 0o644, 0, 0, 0).unwrap();
    for (i, piece) in text.chunks(64 << 10).enumerate() {
        started.fs.test_write(fh, (i * (64 << 10)) as u64, piece).unwrap();
    }
    started.fs.test_release(ino, fh).unwrap();
    started.fs.meta().commit().unwrap();
    started.stop();
    size(&store) - before
}

#[test]
fn compression_sets_the_engine_level() {
    let low = pack_growth_at_level(1);
    let high = pack_growth_at_level(19);
    assert!(low > 0 && high > 0, "{low} {high}");
    assert!(high < low, "level 19 stores less than level 1: {high} against {low} bytes");
}

/// A command that gives no level (seed, rehash, a recovery) writes at the
/// level that the old store used (3), not at the engine default (1).
#[test]
fn an_open_with_no_level_writes_at_zstd_level_3() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    assert_eq!(slicefs_cli::open::open(&app, &store).unwrap().tuning().zstd_level, content::DEFAULT_ZSTD_LEVEL);
    assert_eq!(content::DEFAULT_ZSTD_LEVEL, 3);
    assert_eq!(slicefs_cli::open::store_io(&app, &store).unwrap().store().tuning().zstd_level, 3);
}

#[test]
fn cache_size_warns_it_has_no_effect() {
    let dir = TempDir::new().unwrap();
    // A store that does not exist: the mount stops at its checks, after the
    // note, and never reaches FUSE.
    let (store, mnt) = (dir.path().join("missing"), dir.path().join("mnt"));
    std::fs::create_dir_all(&mnt).unwrap();
    let run = |extra: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs"))
            .arg("mount")
            .arg(&mnt)
            .arg("--store")
            .arg(&store)
            .args(extra)
            .output()
            .unwrap();
        assert!(!out.status.success(), "the mount of a missing store fails");
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout)
    };
    let note = "--cache-size has no effect: the store keeps no object cache";
    assert!(run(&["--cache-size", "1048576"]).contains(note));
    assert!(!run(&[]).contains(note), "the default prints no note");
    assert!(!run(&["--cache-size", "0"]).contains(note), "0 is the default");
}

/// Write the file `name` of `text` in the root directory of a started mount.
fn write_file(started: &slicefs_cli::mount::Started, name: &str, text: &[u8]) {
    let (ino, fh) = started.fs.test_create(1, name, 0o644, 0, 0, 0).unwrap();
    started.fs.test_write(fh, 0, text).unwrap();
    started.fs.test_release(ino, fh).unwrap();
}

/// The names of the engine branches of `store`.
fn branches(store: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(store.join("branch")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn a_mount_commits_to_the_branch_of_this_host() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let files = source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let host = slicefs_cli::host::default_branch().unwrap();
    assert_eq!(branches(&store), vec![host.clone()], "the test flow clones the tag to the branch of this host");

    // A mount writes 3 files and commits them; they are in the head record of
    // the branch of this host, and in no other branch.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let before = started.fs.meta().current_root();
    let new = [("one.txt", b"first".to_vec()), ("two.bin", data(11, 200_000)), ("three.txt", b"third".to_vec())];
    for (name, bytes) in &new {
        write_file(&started, name, bytes);
    }
    started.fs.meta().commit().unwrap();
    assert_ne!(started.fs.meta().current_root(), before, "the commit moved the head");
    started.stop();
    assert_eq!(branches(&store), vec![host.clone()], "the commit made no other branch");

    // The head of the branch is a commit object: its tree is the tree that the
    // mount committed, and the properties of the branch (the note) ride in the
    // engine commit.
    let es = chunk_store::engine::dir_store(&store).unwrap();
    let reader = storage_engine::Reader::open_branch(&es, &host, false).unwrap();
    assert_eq!(reader.commit().kind, metadata::kinds::K_COMMIT);
    let cs = slicefs_cli::open::open_read_only(&app, &store).unwrap();
    let head = metadata::commit::read_head(&cs, reader.commit()).unwrap();
    assert_eq!(head.commit.0, reader.commit().root.0, "the root of the engine commit is the head commit");
    let props = metadata::names::Props::decode(&reader.commit().note).unwrap();
    assert_eq!(props.name.as_deref(), Some(host.as_str()));
    drop(cs);

    // A new mount reads the 3 new files and the seeded ones back.
    let mut want: Vec<(String, Vec<u8>)> = files.clone();
    want.extend(new.iter().map(|(n, b)| (n.to_string(), b.clone())));
    let got = read_all(&store, &names(&want));
    for ((name, want), got) in want.iter().zip(&got) {
        assert!(got == want, "{name}: {} bytes read, {} written", got.len(), want.len());
    }
}

#[test]
fn a_branch_option_writes_that_branch() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let host = slicefs_cli::host::default_branch().unwrap();

    // `--branch other` is a new branch: it starts empty (the seed is on the
    // branch of the host), and it is the only one that the mount writes.
    let args = StartArgs { branch: Some("other".to_string()), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    assert!(started.fs.test_lookup(1, "a.txt").is_err(), "a new branch has no file of the seed");
    write_file(&started, "mine.txt", b"on the other branch");
    started.fs.meta().commit().unwrap();
    started.stop();
    assert_eq!(branches(&store), {
        let mut v = vec![host.clone(), "other".to_string()];
        v.sort();
        v
    });

    // The other branch reads back; the branch of the host is as the seed left it.
    let started = start(&app, &store, &args, None).unwrap();
    let (ino, size) = lookup(&started, "mine.txt");
    assert_eq!(started.fs.test_read(ino, 0, size as u32).unwrap(), b"on the other branch");
    started.stop();
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(started.fs.test_lookup(1, "mine.txt").is_err(), "the branch of the host has no file of the other branch");
    assert!(started.fs.test_lookup(1, "a.txt").is_ok());
    started.stop();
}

#[test]
fn a_second_writer_of_a_branch_is_refused() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let first = start(&app, &store, &StartArgs::default(), None).unwrap();
    // The writer of the branch holds it: a second open of the same branch is
    // refused with the name of the branch, and writes nothing.
    let host = slicefs_cli::host::default_branch().unwrap();
    let err = slicefs_cli::open::store_io_on_branch(&app, &store, &host, None, None).err().expect("a second writer of the branch is refused").to_string();
    assert!(err.contains(&host) && err.contains("is held by a live writer"), "{err}");
    // The store lock keeps a second mount out of the same store directory.
    let err = start(&app, &store, &StartArgs::default(), None).err().expect("a second mount is refused").to_string();
    assert!(err.contains("in use") || err.contains("held") || err.contains("BranchBusy"), "{err}");
    first.stop();
    start(&app, &store, &StartArgs::default(), None).unwrap().stop();
}

#[test]
fn a_journal_that_another_machine_superseded_is_set_aside_at_the_mount() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();
    let host = slicefs_cli::host::default_branch().unwrap();
    let (l1, l2) = (dir.path().join("machine1"), dir.path().join("machine2"));
    let on = |local: &Path| StartArgs { local_dir: Some(local.to_path_buf()), ..StartArgs::default() };

    // Machine 1 writes a file, syncs its write log, and is lost (no commit).
    let started = start(&app, &store, &on(&l1), None).unwrap();
    // A request through the handlers is logged (the `test_*` calls are not).
    let fs = &started.fs;
    let fh = match slicefs_cli::handlers::handle_create(fs, 1, "lost.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        slicefs_cli::handlers::CreateResult::Ok(_, fh, _) => fh,
        _ => panic!("create lost.txt"),
    };
    assert!(matches!(slicefs_cli::handlers::handle_write(fs, fh, 0, b"only in the journal of machine 1"), slicefs_cli::handlers::WriteResult::Ok(_)));
    started.fs.meta().flush_wal().unwrap();
    started.stop();

    // Machine 2 takes the branch from its last commit, and commits a file.
    let started = start(&app, &store, &on(&l2), None).unwrap();
    assert!(started.fs.test_lookup(1, "lost.txt").is_err(), "the branch has the last commit only");
    write_file(&started, "kept.txt", b"of machine 2");
    started.fs.meta().commit().unwrap();
    started.stop();

    // Machine 1 comes back: its journal is set aside, and nothing of it replays.
    let open = slicefs_cli::open::open_branch(&app, &store, &host, Some(&l1), None, true, &storage_engine::OpenOptions::default()).unwrap();
    let kept_at = open.log.set_aside().expect("the journal of machine 1 was set aside").to_path_buf();
    assert!(kept_at.starts_with(&l1), "the records are kept in the local directory: {}", kept_at.display());
    let message = slicefs_cli::mount::set_aside_message(&host, &kept_at);
    assert!(message.starts_with(&format!("the write log of branch {host} was set aside at ")), "{message}");
    assert!(message.ends_with(": another machine wrote the branch since; the records are not replayed"), "{message}");
    // The records can be read from where the message says.
    let mut kept = 0;
    storage_engine::read_aside(&kept_at, &mut |rec| {
        kept += usize::from(matches!(metadata::wal::decode_record(rec), Ok(metadata::wal::Record::Op(_))));
        Ok(())
    })
    .unwrap();
    assert!(kept >= 1, "the set-aside journal has the requests of machine 1");
    drop(open);

    let started = start(&app, &store, &on(&l1), None).unwrap();
    assert!(started.fs.test_lookup(1, "kept.txt").is_ok(), "the head is the commit of machine 2");
    assert!(started.fs.test_lookup(1, "lost.txt").is_err(), "no record of machine 1 was replayed");
    started.stop();
}

/// The requests of the journal of the branch of this host that the last commit
/// of the branch does not cover (the store is not mounted).
fn uncovered_requests(store: &Path) -> usize {
    let host = slicefs_cli::host::default_branch().unwrap();
    let es = chunk_store::engine::dir_store(store).unwrap();
    let from = storage_engine::Reader::open_branch(&es, &host, false).unwrap().commit().cover.map_or(0, |(_, lsn)| lsn);
    let dir = storage_engine::DirHome::new(&content::default_local_dir(store)).journal_path(&host).unwrap();
    let mut n = 0;
    storage_engine::read_records(&dir, from, &mut |rec| {
        n += usize::from(matches!(metadata::wal::decode_record(rec), Ok(metadata::wal::Record::Op(_))));
        Ok(())
    })
    .unwrap();
    n
}

#[test]
fn a_crash_is_replayed_once_and_the_commit_covers_the_log() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    source(dir.path());
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &dir.path().join("src"), "base", None).unwrap();

    // A request that no commit has, and the mount ends with no commit.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let fs = &started.fs;
    let fh = match slicefs_cli::handlers::handle_create(fs, 1, "r.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        slicefs_cli::handlers::CreateResult::Ok(_, fh, _) => fh,
        _ => panic!("create r.txt"),
    };
    assert!(matches!(slicefs_cli::handlers::handle_write(fs, fh, 0, b"replayed once"), slicefs_cli::handlers::WriteResult::Ok(_)));
    started.fs.meta().flush_wal().unwrap();
    started.stop();
    assert!(uncovered_requests(&store) >= 2, "the journal has the create and the write");

    // The next mount replays them and commits: the journal is covered.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let (ino, size) = lookup(&started, "r.txt");
    assert_eq!(started.fs.test_read(ino, 0, size as u32).unwrap(), b"replayed once");
    started.stop();
    assert_eq!(uncovered_requests(&store), 0, "the commit of the recovery covers every replayed request");

    // And the one after finds the file once, not a second create that fails.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    let (ino, size) = lookup(&started, "r.txt");
    assert_eq!(started.fs.test_read(ino, 0, size as u32).unwrap(), b"replayed once");
    started.stop();
}

/// The root of the engine commit of a mount is a bare commit object, and the
/// note keeps the properties of the branch (the ID and the name written by `root clone`)
/// through each commit of the mount.
#[test]
fn a_mount_commit_is_a_bare_commit_on_its_branch() {
    let app = common::app(None);
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"a").unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let host = slicefs_cli::host::default_branch().unwrap();
    let es = chunk_store::engine::dir_store(&store).unwrap();
    let seeded = es.branch(&host).unwrap();
    let props = metadata::names::Props::decode(&seeded.note).unwrap();

    let started = slicefs_cli::mount::start(&app, &store, &slicefs_cli::mount::StartArgs::default(), None).unwrap();
    match slicefs_cli::handlers::handle_create(&started.fs, 1, "b.txt", 0o100_644, 0o022, (501, 20), libc::O_RDWR) {
        slicefs_cli::handlers::CreateResult::Ok(ino, fh, _) => {
            assert!(matches!(slicefs_cli::handlers::handle_release(&started.fs, ino, fh), slicefs_cli::handlers::EmptyResult::Ok));
        }
        _ => panic!("create b.txt"),
    }
    assert!(started.fs.shutdown(), "the final commit");
    let head_commit = started.fs.meta().head_commit().unwrap();
    started.stop();

    let after = es.branch(&host).unwrap();
    assert_eq!(after.kind, metadata::kinds::K_COMMIT, "the root is a commit object, not a head record");
    assert_eq!(after.root.0, head_commit.0, "and it is the head commit of the mount");
    assert_ne!(after.root, seeded.root, "the mount made a new commit");
    assert_eq!(metadata::names::Props::decode(&after.note).unwrap(), props, "the note keeps the properties of the branch");
}

/// A mount of a branch that is not in the store makes it, with the properties of a
/// new branch; a name with a reserved prefix is refused before any record is made.
#[test]
fn a_mount_makes_a_new_branch_with_a_note_and_refuses_a_reserved_name() {
    let app = common::app(None);
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let store = dir.path().join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    let es = chunk_store::engine::dir_store(&store).unwrap();

    let args = slicefs_cli::mount::StartArgs { branch: Some("fresh".into()), ..Default::default() };
    let started = slicefs_cli::mount::start(&app, &store, &args, None).unwrap();
    assert!(started.fs.shutdown());
    started.stop();
    let head = es.branch("fresh").unwrap();
    let props = metadata::names::Props::decode(&head.note).unwrap();
    assert_eq!((props.kind, props.name.as_deref()), (metadata::names::RefKind::Branch, Some("fresh")));

    let before = es.list_branches("", None, 100).unwrap();
    let bad = slicefs_cli::mount::StartArgs { branch: Some("pin/x".into()), ..Default::default() };
    let err = slicefs_cli::mount::start(&app, &store, &bad, None).err().expect("a reserved name is refused").to_string();
    assert!(err.contains("are reserved"), "{err}");
    assert_eq!(es.list_branches("", None, 100).unwrap(), before, "no record was made");
}
