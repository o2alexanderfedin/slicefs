//! The open rules of the store header at the command level
//! (docs/design/store-format.md): every command checks the header before it
//! writes. An unknown incompat flag refuses every command; an unknown
//! ro_compat flag refuses the commands that write and lets the read commands
//! run; a store with data and no header is refused; a new store gets its
//! header first (from `store create`). On each refusal the store tree does
//! not change.

pub mod common;

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use slicefs_cli::header::{self, FORMAT_FILE};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::seed::{run_seed_opts, SeedOptions};
use slicefs_cli::store_create::{self, msg_settings_differ, Request};
use slicefs_cli::test_flow::{create_seed_clone, create_seed_clone_full, create_seed_clone_with};
use slicefs_cli::{content, gc, rehash, scrub, stats};
use tempfile::TempDir;

const INCOMPAT: &str = "incompat test-new-feature r-test";
const RO: &str = "ro_compat test-ro-feature r-test";

/// Names, sizes and blake3 hashes (read in 64 KiB pieces) of all files and
/// directories under `root`, by relative name.
fn tree(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    let mut buf = vec![0u8; 64 << 10];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(root).unwrap().display().to_string();
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                out.insert(format!("{rel}/"), String::new());
                todo.push(p);
                continue;
            }
            let mut f = std::fs::File::open(&p).unwrap();
            let mut h = blake3::Hasher::new();
            loop {
                let n = f.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
            }
            out.insert(rel, format!("{} {}", m.len(), h.finalize().to_hex()));
        }
    }
    out
}

/// A seeded store of one small file at `<dir>/store`, and its source at
/// `<dir>/src`.
fn seeded() -> TempDir {
    seeded_with(&[])
}

/// [`seeded`], where the header of the store also has `lines` (a header is made
/// once, so a test that needs a flag makes the store with it: the hidden
/// `--format-line` option of `store create`). The seed runs with an `App`
/// that knows the test flags, as a newer release would: this build refuses to
/// write a store with an unknown flag.
fn seeded_with(lines: &[&str]) -> TempDir {
    let app = common::builder(slicefs::Config::default()).known_flag("test-new-feature").known_flag("test-ro-feature").build().unwrap();
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    create_seed_clone_full(&app, &dir.path().join("store"), &src, "base", None, (None, None), &lines).unwrap();
    dir
}

/// A seed of `src` into the existing `store` with the tag `name`.
fn seed_named(app: &slicefs::App, store: &Path, src: &Path, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    run_seed_opts(app, store, src, &SeedOptions { name: name.to_owned(), ..SeedOptions::default() }).map(drop)
}

type Outcome = Result<(), String>;

/// Each command that writes the store, as (name, result).
fn write_commands(dir: &Path) -> Vec<(&'static str, Outcome)> {
    let app = common::app(None);
    let (store, src) = (&dir.join("store"), &dir.join("src"));
    let s = |r: Result<(), Box<dyn std::error::Error>>| r.map_err(|e| e.to_string());
    let io = |r: std::io::Result<content::Content>| r.map(drop).map_err(|e| e.to_string());
    vec![
        ("gc", gc::gc_report(&app, store, &gc::GcOptions::default()).map(drop).map_err(|e| e.to_string())),
        ("seed", s(seed_named(&app, store, src, "again"))),
        ("rehash", s(rehash::run_rehash(&app, store, Some(&dir.join("copy")), Some("sha256"), None, false))),
        ("open::open", io(slicefs_cli::open::open(&app, store))),
    ]
}

/// Each command that only reads the store, as (name, result).
fn read_commands(dir: &Path) -> Vec<(&'static str, Outcome)> {
    let app = common::app(None);
    let store = &dir.join("store");
    let s = |r: Result<(), Box<dyn std::error::Error>>| r.map_err(|e| e.to_string());
    vec![
        ("stats", s(stats::run_stats(&app, store, false))),
        ("scrub", s(scrub::run_scrub(&app, store, false))),
        ("open::open_read_only", slicefs_cli::open::open_read_only(&app, store).map(drop).map_err(|e| e.to_string())),
    ]
}

fn mount(store: &Path, args: &StartArgs) -> Outcome {
    let app = common::app(None);
    start(&app, store, args, None).map(|s| {
        s.stop();
    }).map_err(|e| e.to_string())
}

/// Assert that each result is an error whose text has every part of `parts`.
fn assert_refused(results: &[(&str, Outcome)], parts: &[&str]) {
    for (name, r) in results {
        let err = r.as_ref().err().unwrap_or_else(|| panic!("{name} is refused"));
        assert!(parts.iter().all(|p| err.contains(p)), "{name}: {err}");
    }
}

/// [Incompat]: an unknown incompat flag refuses every command; the message
/// names the flag and its release.
#[test]
fn incompat_flag_is_refused_at_every_open_point() {
    let dir = seeded_with(&[INCOMPAT]);
    let store = dir.path().join("store");
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["test-new-feature", "r-test"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// [Ro-compat]: an unknown ro_compat flag refuses the commands that write,
/// also gc (it writes nothing).
#[test]
fn ro_compat_flag_refuses_write_commands() {
    let app = common::app(None);
    let dir = seeded_with(&[RO]);
    let store = dir.path().join("store");
    let before = tree(&store);
    assert_refused(&write_commands(dir.path()), &["test-ro-feature", "r-test"]);
    assert_eq!(tree(&store), before, "the store tree does not change");

    assert_refused(&[("gc", gc::gc_report(&app, &store, &gc::GcOptions::default()).map(drop).map_err(|e| e.to_string()))], &["test-ro-feature"]);
    assert_eq!(tree(&store), before, "gc writes nothing");
}

/// [Ro-compat]: the read commands run on a store with an unknown ro_compat
/// flag and change nothing.
#[test]
fn ro_compat_flag_allows_read_commands() {
    let dir = seeded_with(&[RO]);
    let store = dir.path().join("store");
    let before = tree(&store);
    for (name, r) in read_commands(dir.path()) {
        assert!(r.is_ok(), "{name}: {r:?}");
    }
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// [Ro options]: a ro_compat mount refuses `--hash`.
#[test]
fn ro_compat_mount_refuses_hash() {
    let dir = seeded_with(&[RO]);
    let store = dir.path().join("store");
    let before = tree(&store);
    let hash = StartArgs { hash: Some("blake3-256".to_string()), ..Default::default() };
    assert_refused(&[("mount --hash", mount(&store, &hash))], &["--hash", "test-ro-feature"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// [New store]: a store with data and no header is refused by every
/// command; no header is written.
#[test]
fn data_and_no_header_is_refused_at_every_open_point() {
    let dir = seeded();
    let store = dir.path().join("store");
    // The tags of the store are gone; the head log and the packs stay.
    std::fs::remove_dir_all(store.join("name")).unwrap();
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    // The seed asks the probe of `store create` first, which refuses the path
    // with its own text; every other command has the text of the header check.
    let at = all.iter().position(|(name, _)| *name == "seed").unwrap();
    let (_, seed) = all.remove(at);
    let p = store.display();
    let text = format!("{p} is not a store: it has a tag or a branch but no store header (the tag sys/format). Nothing was written. Give a new path or an empty directory.");
    assert_eq!(seed, Err(text));
    assert_refused(&all, &["sys/format is missing"]);
    // The check of the data opens the store (it has a branch), and the open
    // makes the empty engine directory name/ again. Nothing is in it.
    let mut after = tree(&store);
    assert_eq!(after.remove("name/").as_deref(), Some(""), "only the empty name/ is new");
    assert_eq!(after, before, "no header is written");
}

/// Put a `FORMAT` file of the number `n` into the store `store`: the header of
/// an older SliceFS.
fn plant_format_file(store: &Path, n: u32, text: &str) {
    std::fs::write(store.join(FORMAT_FILE), format!("slicefs-store {n} ({text})\nnode 000102030405060708090a0b0c0d0e0f\n")).unwrap();
}

/// [Number]: a directory with a FORMAT file of format 6 is refused with its
/// number and the words "no migration tool".
#[test]
fn a_format_6_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    plant_format_file(&store, 6, "metadata and file content in packs, tagged object IDs");
    let results = [
        ("mount", mount(&store, &StartArgs::default())),
        ("stats", stats::run_stats(&common::app(None), &store, false).map_err(|e| e.to_string())),
    ];
    assert_refused(&results, &["store format 6 in a FORMAT file is not supported", "no migration tool"]);
}

/// [Number]: a format-7 store (made by release v2.3.0) is refused by every
/// command, with the message that names its number and the upgrade page; no file changes
/// and no lock file is left.
#[test]
fn a_format_7_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    plant_format_file(&store, 7, "store header with feature flags");
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["store format 7 in a FORMAT file is not supported", "no migration tool", "docs/user/upgrade.md"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// REG-03, D9: a format-8 store (no commits, no refs) is refused by every
/// command with a text that names its format; no file changes and no lock
/// file is left. A format 11 header with no node line, no refs flag or no
/// engine flag is refused too.
#[test]
fn a_format_8_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    let text = common::header_text(&store);
    plant_format_file(&store, 8, "store header with feature flags, prolly metadata maps");
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["store format 8 in a FORMAT file is not supported"]);
    assert_eq!(tree(&store), before, "the store tree does not change");

    // A format 11 header without its node line, and one without each flag.
    for drop_prefix in ["node ", "incompat refs", "incompat engine"] {
        let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with(drop_prefix)).collect();
        let other = TempDir::new().unwrap();
        common::make_header(other.path(), &(kept.join("\n") + "\n"));
        let results = [("mount", mount(other.path(), &StartArgs::default())), ("stats", stats::run_stats(&common::app(None), other.path(), false).map_err(|e| e.to_string()))];
        assert_refused(&results, &["FORMAT line"]);
    }
}

/// D-03: a store of format 10 (the format before the Phase 48 layout) is
/// refused by every command with M2: it names the number 10 and the number
/// 11 of this build, says that no migration tool exists and points to
/// docs/user/upgrade.md. No file of the store changes.
#[test]
fn a_format_10_store_is_refused() {
    let new = seeded();
    let text = common::header_text(&new.path().join("store"));
    assert!(text.starts_with(&format!("slicefs-store {} ", header::FORMAT_NUMBER)), "{text}");
    assert_eq!(header::FORMAT_NUMBER, 11);
    let (_, rest) = text.split_once('\n').unwrap();
    let old = format!("slicefs-store 10 (engine store: header with feature flags, commits and refs)\n{rest}");

    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    common::make_header(&store, &old);
    std::fs::create_dir_all(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src").join("a.txt"), b"hello").unwrap();
    // The empty `lock-<space>` files of the directory medium are left out: a
    // command can make one before it reads the header (they hold no data).
    let data = |t: BTreeMap<String, String>| -> BTreeMap<String, String> { t.into_iter().filter(|(k, _)| !k.starts_with("lock-")).collect() };
    let before = data(tree(&store));
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["store format 10 is not supported: this SliceFS reads format 11", "no migration tool exists", "docs/user/upgrade.md"]);
    assert_eq!(data(tree(&store)), before, "the store tree does not change");
    assert!(!dir.path().join("copy").exists(), "rehash makes no copy");
}

/// [IN-02]: a format 8 store whose root record fields are flat maps (a
/// store of an interim build) is refused by the writable mount, the
/// read-only mount and `start` with M19, which names the store; no file of
/// the store changes and no lock file is left.
#[test]
fn an_interim_flat_map_store_is_refused_with_m19() {
    let app = common::app(None);
    use metadata::commit::{write_commit, Commit};
    use metadata::store_io::{put_value, NodeWriter};
    use metadata::wal::WalConfig;
    use slicefs_cli::mount::{load_store, load_store_read_only};

    let dir = seeded();
    let store = dir.path().join("store");
    {
        // A 164-byte root record whose four map fields are plain values,
        // committed as the head of the branch.
        let (meta, io, _log) = load_store(&app, &store, WalConfig::PerOp, None).unwrap();
        let cs = std::sync::Arc::clone(io.lock().unwrap().store());
        let mut root = Vec::new();
        root.extend_from_slice(&1u64.to_le_bytes());
        root.extend_from_slice(&3u64.to_le_bytes());
        for i in 0..4 {
            root.extend_from_slice(&put_value(&cs, format!("flat map {i}").as_bytes()).unwrap().0);
        }
        root.extend_from_slice(&5u64.to_le_bytes());
        root.extend_from_slice(&2u64.to_le_bytes());
        assert_eq!(root.len(), 164);
        let key = metadata::store_io::put_object(&cs, metadata::kinds::K_ROOT, &root).unwrap();
        // A commit object whose tree is the planted root, durable before the
        // head record that names it.
        let commit = Commit { tree: key, parents: vec![], time: 0, node: [0; 16], message: None, view: None };
        let mut w = NodeWriter::new(std::sync::Arc::clone(&cs));
        let commit_key = write_commit(&mut w, &commit);
        w.result().unwrap();
        cs.sync().unwrap();
        // The engine commit that names it: committed by the writer that put the
        // objects, so the commit names the packs that hold them.
        let note = cs.branch_head().expect("a seeded head").note;
        let log = meta.branch_log().expect("a journal");
        cs.commit_branch(&log, chunk_store::ObjectId(commit_key.0), metadata::kinds::K_COMMIT, &note, None).unwrap();
        meta.shutdown_wal().unwrap();
        drop(log);
        drop(meta);
        drop(cs);
        drop(io);
        drop(_log);
    }
    let before = tree(&store);
    let m19 = header::msg_interim_flat_maps(&store);
    assert!(m19.contains(&store.display().to_string()), "{m19}");

    let flag = header::Flag {
        class: header::Class::RoCompat,
        name: "test-ro-feature".to_string(),
        release: "r-test".to_string(),
    };
    let results = [
        ("load_store", load_store(&app, &store, WalConfig::PerOp, None).map(drop).map_err(|e| e.to_string())),
        ("load_store_read_only", load_store_read_only(&app, &store, &flag).map(drop).map_err(|e| e.to_string())),
        ("mount", mount(&store, &StartArgs::default())),
    ];
    for (name, r) in &results {
        assert_eq!(r.as_ref().err(), Some(&m19), "{name}");
    }
    // A writable open takes the writer lease of the branch (the branch record and
    // the journal note change); no other file changes.
    let without_branch = |t: BTreeMap<String, String>| -> BTreeMap<String, String> {
        t.into_iter().filter(|(k, _)| !k.starts_with("branch/") && !k.starts_with("local/")).collect()
    };
    assert_eq!(without_branch(tree(&store)), without_branch(before), "the store tree does not change");
}

/// [Durable first]: the test flow (`store create`, then the seed) into a new
/// directory writes the header of a new store (format 11, a random node ID,
/// the refs and engine flags, the default hash).
#[test]
fn seed_writes_the_header_first() {
    let dir = seeded();
    let text = common::header_text(&dir.path().join("store"));
    let node = header::parse(&dir.path().join("store"), &text).unwrap().node().expect("a node line");
    assert_eq!(text, header::marker(chunk_store::DEFAULT_HASHER, node));
    assert!(!dir.path().join("store").join(FORMAT_FILE).exists(), "there is no FORMAT file");
}

/// [Empty store reads]: stats of an empty store with no header writes
/// nothing.
#[test]
fn an_empty_store_read_writes_nothing() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("pack")).unwrap();
    stats::run_stats(&app, dir.path(), false).unwrap();
    assert!(!dir.path().join(FORMAT_FILE).exists(), "no FORMAT file is written");
    assert!(header::read(&app, dir.path()).unwrap().is_none(), "no header is written");
    assert!(!dir.path().join("name").exists(), "no engine space is made");
}

/// A command that writes an existing store (gc, rehash) refuses a path with no store and makes nothing there.
#[test]
fn a_write_command_on_no_store_makes_nothing() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let (missing, empty) = (dir.path().join("missing"), dir.path().join("empty"));
    std::fs::create_dir_all(&empty).unwrap();
    for store in [&missing, &empty] {
        let s = |r: Result<(), Box<dyn std::error::Error>>| r.map_err(|e| e.to_string());
        let results = [
            ("gc", gc::gc_report(&app, store, &gc::GcOptions::default()).map(drop).map_err(|e| e.to_string())),
            ("rehash", s(rehash::run_rehash(&app, store, Some(&dir.path().join("copy")), Some("sha256"), None, false))),
        ];
        assert_refused(&results, &["store not found at"]);
    }
    assert!(!missing.exists(), "no directory is made");
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0, "nothing is made");
}

// ── The header is the tag sys/format (plan 41-16) ────────────────────────────

/// The commit of the tag `sys/format` of `store`, read from the engine.
fn format_commit(store: &Path) -> storage_engine::Commit {
    chunk_store::engine::dir_store(store).unwrap().tag(header::FORMAT_TAG).expect("the tag sys/format exists")
}

/// The header of a new store is one object of kind `K_FORMAT` under the
/// create-once tag `sys/format`. There is no FORMAT file, and the open path of
/// a mount reads the header from the tag.
#[test]
fn the_format_lives_in_the_sys_format_tag() {
    let app = common::app(None);
    let dir = seeded();
    let store = dir.path().join("store");
    let commit = format_commit(&store);
    assert_eq!(commit.kind, metadata::kinds::K_FORMAT);
    assert_eq!(commit.root.tag(), chunk_store::ObjectHasher::tag(chunk_store::DEFAULT_HASHER), "the id of the header has the tag byte of the hash of the store");

    let text = common::header_text(&store);
    assert!(text.starts_with(header::FORMAT), "{text}");
    assert!(!store.join(FORMAT_FILE).exists(), "a new store has no FORMAT file");

    // The open that a mount uses reads the header from the tag.
    let opened = header::check(&app, &store, header::Want::Mount).unwrap();
    assert_eq!(opened.header.expect("a header").format, 11);
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert_eq!(started.fs.content().hasher().name(), "blake3-256");
    started.stop();
    assert!(!store.join(FORMAT_FILE).exists(), "a mount makes no FORMAT file");
}

/// The hash and the chunk profile of the store are in the record: a store of
/// SHA-256 with chunks up to 16 MiB opens from `sys/format`, the id of the
/// header has the SHA-256 tag, and the front has the hash and the profile.
#[test]
fn a_sha256_store_with_16mib_chunks_opens_from_sys_format() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    let profile = chunk_store::ChunkProfile::new(1 << 20, 4 << 20, 16 << 20).unwrap();
    create_seed_clone_with(&app, &store, &src, "base", Some("sha256"), Some(profile)).unwrap();

    assert_eq!(format_commit(&store).root.tag(), chunk_store::ObjectHasher::tag(&chunk_store::hash::Sha256), "the id of the header is made with SHA-256");
    let text = common::header_text(&store);
    assert!(text.lines().any(|l| l == "hash sha256") && text.lines().any(|l| l == "chunks 1048576 4194304 16777216"), "{text}");
    assert!(!store.join(FORMAT_FILE).exists());

    let cs = slicefs_cli::open::open(&app, &store).unwrap();
    assert_eq!((cs.hasher().name(), cs.profile()), ("sha256", profile));
    drop(cs);
    let ro = slicefs_cli::open::open_read_only(&app, &store).unwrap();
    assert_eq!((ro.hasher().name(), ro.profile()), ("sha256", profile));
    drop(ro);
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert_eq!((started.fs.content().hasher().name(), started.fs.content().profile()), ("sha256", profile));
    started.stop();
}

/// A header whose `hash` line does not name the hash of its own id is refused
/// at every open, and the message names both hashes. The store is not changed.
#[test]
fn a_hash_line_that_does_not_match_the_id_is_refused_at_every_open() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let text = format!("{}hash sha256\nincompat {} {}\n", header::marker(chunk_store::DEFAULT_HASHER, [7; 16]).replace("hash blake3-256\n", ""), header::HASH_SHA256_FLAG, header::HASH_SHA256_RELEASE);
    common::make_header_with(&store, chunk_store::DEFAULT_HASHER, &text);
    let before = tree(&store);
    let mut all = read_commands(dir.path());
    all.push(("open::open", slicefs_cli::open::open(&app, &store).map(drop).map_err(|e| e.to_string())));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["hash sha256", "blake3-256", "object id"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// A second seed of a store with data makes a new tag (OBJ-04, plan 49-07):
/// the header bytes stay. `store create` with the hash of the store finds it;
/// with another hash it is refused and changes nothing. The create of the
/// header itself is create-once.
#[test]
fn a_second_seed_keeps_the_header() {
    let app = common::app(None);
    let dir = seeded();
    let (store, src) = (dir.path().join("store"), dir.path().join("src"));
    let header_before = common::header_text(&store);
    seed_named(&app, &store, &src, "second").expect("a seed into a store with data makes a new tag");
    create_seed_clone(&app, &store, &src, "third", Some("blake3-256")).expect("the hash of the store is accepted");
    assert_eq!(common::header_text(&store), header_before, "the header does not change");
    let before = tree(&store);
    let err = create_seed_clone(&app, &store, &src, "fourth", Some("sha256")).unwrap_err().to_string();
    assert_eq!(err, msg_settings_differ(&store, &["hash: the store has blake3-256, the command asks for sha256".to_owned()]));
    assert!(err.contains("the store exists with other settings"), "{err}");
    assert_eq!(tree(&store), before, "a refused create changes nothing");
    // The create of the header itself is create-once.
    let err = header::create(&app, &store).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(tree(&store), before, "a refused create changes nothing");
}

/// The state that a crash leaves before the tag exists (engine directories
/// and an orphan pack, no tag) is no store: `seed` refuses it with the
/// `store create` advice, and `store create` then makes it. A header that
/// exists with no head log is a store that `store create` made (or a seed
/// that a crash stopped): the seed goes on with that header.
#[test]
fn a_seed_goes_on_after_a_crash_before_the_tag_or_before_the_head() {
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();

    // Engine directories and a pack that nothing names; no tag.
    let first = dir.path().join("first");
    std::fs::create_dir_all(first.join("pack")).unwrap();
    std::fs::write(first.join("pack").join("orphan"), b"x").unwrap();
    drop(chunk_store::engine::dir_store(&first).unwrap());
    assert!(header::read(&app, &first).unwrap().is_none());
    let err = seed_named(&app, &first, &src, "base").unwrap_err().to_string();
    assert_eq!(err, format!("no store at {p}; run slicefs store create {p}", p = first.display()));
    assert!(header::read(&app, &first).unwrap().is_none(), "a refused seed makes no header");
    create_seed_clone(&app, &first, &src, "base", None).unwrap();
    assert_eq!(format_commit(&first).kind, metadata::kinds::K_FORMAT);

    // The header is there and the head log is not.
    let second = dir.path().join("second");
    header::create(&app, &second).unwrap();
    let node = header::read_parsed(&app, &second).unwrap().unwrap().node().unwrap();
    create_seed_clone(&app, &second, &src, "base", None).unwrap();
    assert_eq!(header::read_parsed(&app, &second).unwrap().unwrap().node().unwrap(), node, "the header is the one that was made first");
    let started = start(&app, &second, &StartArgs::default(), None).unwrap();
    started.stop();
}

/// The hidden `--format-line` option of `store create`: the lines go into the
/// header of a new store, a seed by a release that knows the flags finishes,
/// and a bad line makes no store. The binary takes the option on `store
/// create`; its own seed is then refused by the unknown flag.
#[test]
fn the_format_line_option_makes_a_store_with_the_flag() {
    let app = common::app(None);
    let dir = seeded_with(&[INCOMPAT, "compat test-compat-feature r-test"]);
    let text = common::header_text(&dir.path().join("store"));
    assert!(text.ends_with(&format!("{INCOMPAT}\ncompat test-compat-feature r-test\n")), "{text}");

    let bad = TempDir::new().unwrap();
    let store = bad.path().join("store");
    let lines = ["incompat Bad_Name r-test".to_string()];
    let err = store_create::create(&app, &store, &Request { lines: &lines, ..Request::default() }).unwrap_err().to_string();
    assert!(err.contains("bad feature flag line"), "{err}");
    assert!(header::read(&app, &store).unwrap().is_none() && !store.join("name").exists() && !store.join("segments").exists(), "a bad line makes no store");

    // The command line takes the option on `store create`.
    let cli = bad.path().join("cli");
    let (ok, text) = slicefs(&["store".as_ref(), "create".as_ref(), cli.as_os_str(), "--format-line".as_ref(), RO.as_ref()]);
    assert!(ok, "{text}");
    assert!(common::header_text(&cli).contains(RO));
    // This build does not know the flag, so its seed (a write) is refused by it.
    let src = dir.path().join("src");
    let (ok, text) = slicefs(&["seed".as_ref(), cli.as_os_str(), src.as_os_str(), "--name".as_ref(), "base".as_ref()]);
    assert!(!ok && text.contains("test-ro-feature") && text.contains("r-test"), "{text}");
}

/// Two creates of one new store at the same time: one wins, and the header is
/// whole.
#[test]
fn two_creates_of_a_store_make_one_header() {
    for _ in 0..10 {
        let dir = TempDir::new().unwrap();
        let store = dir.path().join("store");
        let go = std::sync::Arc::new(std::sync::Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (store, go, app) = (store.clone(), std::sync::Arc::clone(&go), common::app(None));
                std::thread::spawn(move || {
                    go.wait();
                    header::create(&app, &store).map_err(|e| e.kind())
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
        assert!(results.contains(&Err(std::io::ErrorKind::AlreadyExists)), "{results:?}");
        header::parse(&store, &common::header_text(&store)).unwrap();
    }
}

/// Run the `slicefs` binary with `args`: (success, stdout and stderr).
fn slicefs(args: &[&std::ffi::OsStr]) -> (bool, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

/// A store that the binary makes with the hidden option of `store create`,
/// for the tests of unknown flags. The seed of the binary into it is refused
/// by the flag (a seed writes) and changes nothing; then a release that knows
/// the flag seeds it, so the commands of a test run on a store with data.
fn cli_created(line: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    let (ok, text) = slicefs(&["store".as_ref(), "create".as_ref(), store.as_os_str(), "--format-line".as_ref(), line.as_ref()]);
    assert!(ok, "store create with --format-line {line:?}: {text}");
    let before = tree(&store);
    let (ok, text) = slicefs(&["seed".as_ref(), store.as_os_str(), src.as_os_str(), "--name".as_ref(), "base".as_ref()]);
    let flag = line.split(' ').nth(1).unwrap();
    assert!(!ok && text.contains(flag), "seed into a store with {line:?}: {text}");
    assert_eq!(tree(&store), before, "a refused seed changes nothing");
    let knows = common::builder(slicefs::Config::default()).known_flag(flag).build().unwrap();
    create_seed_clone(&knows, &store, &src, "base", None).unwrap();
    (dir, store)
}

/// The hidden `--format-line` option makes a store with an unknown incompat
/// flag, and every command that opens it refuses it by the name of the flag.
#[test]
fn an_unknown_incompat_flag_refuses_the_store() {
    let (_dir, store) = cli_created("incompat test-new-feature r-test");
    for cmd in ["stats", "scrub", "gc"] {
        let (ok, text) = slicefs(&[cmd.as_ref(), store.as_os_str()]);
        assert!(!ok && text.contains("test-new-feature") && text.contains("r-test"), "{cmd}: {text}");
    }
}

/// With an unknown ro_compat flag the read commands run and a write command is
/// refused by the name of the flag.
#[test]
fn an_unknown_ro_compat_flag_gives_read_only() {
    let (_dir, store) = cli_created("ro_compat test-ro-feature r-test");
    let (ok, text) = slicefs(&["stats".as_ref(), store.as_os_str()]);
    assert!(ok && text.contains("Access           : read-only") && text.contains("ro_compat test-ro-feature"), "{text}");
    let (ok, text) = slicefs(&["scrub".as_ref(), store.as_os_str()]);
    assert!(ok, "{text}");
    let (ok, text) = slicefs(&["gc".as_ref(), store.as_os_str()]);
    assert!(!ok && text.contains("test-ro-feature"), "{text}");
}

/// A directory with a FORMAT file that says 9, or 10, is refused by every
/// command with the number in that file and the words "no migration tool
/// exists"; no file changes.
#[test]
fn a_format_file_store_is_refused_by_number() {
    for n in [9, 10] {
        let dir = seeded();
        let store = dir.path().join("store");
        plant_format_file(&store, n, "an older store");
        let before = tree(&store);
        let mut all = write_commands(dir.path());
        all.extend(read_commands(dir.path()));
        all.push(("mount", mount(&store, &StartArgs::default())));
        assert_refused(&all, &[&format!("store format {n} in a FORMAT file is not supported"), "no migration tool exists"]);
        assert_eq!(tree(&store), before, "format {n}: the store tree does not change");
    }
}
