//! The open rules of the store header at the command level
//! (docs/design/store-format.md): every command checks the header before it
//! writes. An unknown incompat flag refuses every command; an unknown
//! ro_compat flag refuses the commands that write and lets the read commands
//! run; a store with data and no header is refused; a new store gets its
//! header first. On each refusal the store tree does not change.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

use slicefs_cli::header::{self, FORMAT_FILE};
use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::{content, gc, scrub, seed, stats};
use tempfile::TempDir;

const INCOMPAT: &str = "incompat test-new-feature r-test\n";
const RO: &str = "ro_compat test-ro-feature r-test\n";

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
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    seed::run_seed(&dir.path().join("store"), &src).unwrap();
    dir
}

fn append_line(store: &Path, line: &str) {
    let mut f = std::fs::OpenOptions::new().append(true).open(store.join(FORMAT_FILE)).unwrap();
    f.write_all(line.as_bytes()).unwrap();
}

type Outcome = Result<(), String>;

/// Each command that writes the store, as (name, result).
fn write_commands(dir: &Path) -> Vec<(&'static str, Outcome)> {
    let (store, src) = (&dir.join("store"), &dir.join("src"));
    let s = |r: Result<(), Box<dyn std::error::Error>>| r.map_err(|e| e.to_string());
    let io = |r: std::io::Result<content::Content>| r.map(drop).map_err(|e| e.to_string());
    vec![
        ("gc", gc::gc_report(store, false).map(drop).map_err(|e| e.to_string())),
        ("seed", s(seed::run_seed(store, src))),
        ("content::open", io(content::open(store))),
    ]
}

/// Each command that only reads the store, as (name, result).
fn read_commands(dir: &Path) -> Vec<(&'static str, Outcome)> {
    let store = &dir.join("store");
    let s = |r: Result<(), Box<dyn std::error::Error>>| r.map_err(|e| e.to_string());
    vec![
        ("stats", s(stats::run_stats(store, false))),
        ("scrub", s(scrub::run_scrub(store, false))),
        ("content::open_read_only", content::open_read_only(store).map(drop).map_err(|e| e.to_string())),
    ]
}

fn mount(store: &Path, args: &StartArgs) -> Outcome {
    start(store, args, None).map(|s| {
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
    let dir = seeded();
    let store = dir.path().join("store");
    append_line(&store, INCOMPAT);
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["test-new-feature", "r-test"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// [Ro-compat]: an unknown ro_compat flag refuses the commands that write,
/// also gc of a mounted store (no `gc.request` is written).
#[test]
fn ro_compat_flag_refuses_write_commands() {
    let dir = seeded();
    let store = dir.path().join("store");
    append_line(&store, RO);
    let before = tree(&store);
    assert_refused(&write_commands(dir.path()), &["test-ro-feature", "r-test"]);
    assert_eq!(tree(&store), before, "the store tree does not change");

    std::fs::write(store.join("mount.lock"), b"").unwrap();
    let locked = tree(&store);
    assert_refused(&[("gc of a mounted store", gc::gc_report(&store, false).map(drop).map_err(|e| e.to_string()))], &["test-ro-feature"]);
    assert_eq!(tree(&store), locked, "no gc.request is written");
}

/// [Ro-compat]: the read commands run on a store with an unknown ro_compat
/// flag and change nothing.
#[test]
fn ro_compat_flag_allows_read_commands() {
    let dir = seeded();
    let store = dir.path().join("store");
    append_line(&store, RO);
    let before = tree(&store);
    for (name, r) in read_commands(dir.path()) {
        assert!(r.is_ok(), "{name}: {r:?}");
    }
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// Every command refuses `store` with a message that has all of `parts`, and
/// the store tree does not change.
fn assert_refused_everywhere(dir: &Path, parts: &[&str]) {
    let store = dir.join("store");
    let before = tree(&store);
    let mut all = write_commands(dir);
    all.extend(read_commands(dir));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, parts);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// INT-01 (as amended): a store that names the hash sha256 is refused by
/// every command, with a message that names the hash. It is never read as a
/// BLAKE3-256 store.
#[test]
fn a_sha256_store_is_refused_by_name() {
    let dir = seeded();
    let store = dir.path().join("store");
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    assert!(text.contains("hash blake3-256\n"));
    std::fs::write(store.join(FORMAT_FILE), text.replace("hash blake3-256\n", "hash sha256\nincompat hash-sha256 v2.3\n")).unwrap();
    assert_refused_everywhere(dir.path(), &["this SliceFS reads only BLAKE3-256 stores; the store uses sha256"]);
    // A store with no name of another hash can still hold SHA-256 objects:
    // the old flag alone is refused too.
    std::fs::write(store.join(FORMAT_FILE), format!("{text}incompat hash-sha256 v2.3\n")).unwrap();
    assert_refused_everywhere(dir.path(), &["this SliceFS reads only BLAKE3-256 stores; the store uses sha256"]);
    // Another unknown hash name is refused by its own name.
    std::fs::write(store.join(FORMAT_FILE), text.replace("hash blake3-256\n", "hash md5\n")).unwrap();
    assert_refused_everywhere(dir.path(), &["this SliceFS reads only BLAKE3-256 stores; the store uses md5"]);
}

/// INT-01 (as amended): a store with another chunk profile than 4/8/32 KiB is
/// refused by every command, with a message that names the profile.
#[test]
fn a_non_default_chunk_profile_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    append_line(&store, "chunks 16384 65536 262144\nro_compat chunk-profile v2.3\n");
    assert_refused_everywhere(dir.path(), &["this SliceFS reads only the chunk profile 4K/8K/32K; the store uses 16/64/256 KiB"]);
}

/// `seed` has no `--hash` and no `--chunk-profile`; `mount` has neither;
/// `rehash` is no command.
#[test]
fn seed_has_no_hash_or_chunk_profile_option() {
    use clap::Parser;
    for args in [
        &["slicefs", "seed", "s", "src", "--hash", "blake3-256"][..],
        &["slicefs", "seed", "s", "src", "--chunk-profile", "4/8/32"][..],
        &["slicefs", "mount", "m", "--store", "s", "--hash", "blake3-256"][..],
        &["slicefs", "mount", "m", "--store", "s", "--chunk-profile", "4/8/32"][..],
    ] {
        let e = slicefs_cli::cli::Cli::try_parse_from(args).expect_err("the option is removed");
        assert_eq!(e.kind(), clap::error::ErrorKind::UnknownArgument, "{e}");
    }
    let e = slicefs_cli::cli::Cli::try_parse_from(["slicefs", "rehash", "--to", "blake3-256", "s"]).expect_err("rehash is removed");
    assert_eq!(e.kind(), clap::error::ErrorKind::InvalidSubcommand, "{e}");
}

/// [New store]: a store with data and no header is refused by every
/// command; no header is written.
#[test]
fn data_and_no_header_is_refused_at_every_open_point() {
    let dir = seeded();
    let store = dir.path().join("store");
    std::fs::remove_file(store.join(FORMAT_FILE)).unwrap();
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["FORMAT is missing"]);
    assert_eq!(tree(&store), before, "no header is written");
}

/// [Number]: a format-6 store is refused with the older-SliceFS message.
#[test]
fn a_format_6_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    let (_, rest) = text.split_once('\n').unwrap();
    std::fs::write(store.join(FORMAT_FILE), format!("slicefs-store 6 (metadata and file content in packs, tagged object IDs)\n{rest}")).unwrap();
    let results = [
        ("mount", mount(&store, &StartArgs::default())),
        ("stats", stats::run_stats(&store, false).map_err(|e| e.to_string())),
    ];
    assert_refused(&results, &["older SliceFS (store format 6, no feature flags)"]);
}

/// [Number]: a format-7 store (made by release v2.3.0) is refused by every
/// command, with the message that names the upgrade page; no file changes
/// and no lock file is left.
#[test]
fn a_format_7_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    let (_, rest) = text.split_once('\n').unwrap();
    std::fs::write(store.join(FORMAT_FILE), format!("slicefs-store 7 (store header with feature flags)\n{rest}")).unwrap();
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["store format 7, flat metadata maps", "docs/user/upgrade.md"]);
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// REG-03, D9: a format-8 store (no commits, no refs) is refused by every
/// command with a text that names its format; no file changes and no lock
/// file is left. A format 9 header with no node line or no refs flag is
/// refused too.
#[test]
fn a_format_8_store_is_refused() {
    let dir = seeded();
    let store = dir.path().join("store");
    let text = std::fs::read_to_string(store.join(FORMAT_FILE)).unwrap();
    let hash_line = text.lines().find(|l| l.starts_with("hash ")).unwrap();
    std::fs::write(store.join(FORMAT_FILE), format!("slicefs-store 8 (store header with feature flags, prolly metadata maps)\n{hash_line}\n")).unwrap();
    let before = tree(&store);
    let mut all = write_commands(dir.path());
    all.extend(read_commands(dir.path()));
    all.push(("mount", mount(&store, &StartArgs::default())));
    assert_refused(&all, &["store format 8"]);
    assert_eq!(tree(&store), before, "the store tree does not change");

    // A format 9 header without its node line, and one without the flag.
    for drop_prefix in ["node ", "incompat refs"] {
        let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with(drop_prefix)).collect();
        std::fs::write(store.join(FORMAT_FILE), kept.join("\n") + "\n").unwrap();
        let results = [("mount", mount(&store, &StartArgs::default())), ("stats", stats::run_stats(&store, false).map_err(|e| e.to_string()))];
        assert_refused(&results, &["FORMAT line"]);
    }
}

/// [IN-02]: a format 8 store whose root record fields are flat maps (a
/// store of an interim build) is refused by the writable mount, the
/// read-only mount and `start` with M19, which names the store; no file of
/// the store changes and no lock file is left.
#[test]
fn an_interim_flat_map_store_is_refused_with_m19() {
    use metadata::commit::{write_commit, Commit};
    use metadata::segment::{scan_store, write_switch_segment, RootState};
    use metadata::store_io::{put_value, NodeWriter};
    use metadata::wal::WalConfig;
    use slicefs_cli::mount::{load_store, load_store_read_only};

    let dir = seeded();
    let store = dir.path().join("store");
    {
        // A 197-byte root record whose five map fields are plain values,
        // logged as the last root.
        let (meta, io, _locks) = load_store(&store, WalConfig::PerOp).unwrap();
        let cs = std::sync::Arc::clone(io.lock().unwrap().store());
        let mut root = Vec::new();
        root.extend_from_slice(&1u64.to_le_bytes());
        root.extend_from_slice(&3u64.to_le_bytes());
        for i in 0..5 {
            root.extend_from_slice(&put_value(&cs, format!("flat map {i}").as_bytes()).unwrap().0);
        }
        root.extend_from_slice(&5u64.to_le_bytes());
        root.extend_from_slice(&2u64.to_le_bytes());
        assert_eq!(root.len(), 197);
        let key = put_value(&cs, &root).unwrap();
        // A commit object whose tree is the planted root, durable before the
        // switch segment that names it as the head.
        let commit = Commit { tree: key, parents: vec![], time: 0, node: [0; 16], message: None };
        let mut w = NodeWriter::new(std::sync::Arc::clone(&cs));
        let commit_key = write_commit(&mut w, &commit);
        w.result().unwrap();
        cs.sync().unwrap();
        meta.shutdown_wal().unwrap();
        drop(meta);
        let segs = store.join("segments");
        let state = scan_store(&segs).unwrap();
        let owner = state.head.expect("a seeded head").owner;
        let planted = RootState { owner, commit: commit_key, root: key, registry: state.registry.encode_checkpoint() };
        write_switch_segment(&segs, &planted).unwrap();
    }
    assert!(!store.join("mount.lock").exists());
    let before = tree(&store);
    let m19 = header::msg_interim_flat_maps(&store);
    assert!(m19.contains(&store.display().to_string()), "{m19}");

    let flag = header::Flag {
        class: header::Class::RoCompat,
        name: "test-ro-feature".to_string(),
        release: "r-test".to_string(),
    };
    let results = [
        ("load_store", load_store(&store, WalConfig::PerOp).map(drop).map_err(|e| e.to_string())),
        ("load_store_read_only", load_store_read_only(&store, &flag).map(drop).map_err(|e| e.to_string())),
        ("mount", mount(&store, &StartArgs::default())),
    ];
    for (name, r) in &results {
        assert_eq!(r.as_ref().err(), Some(&m19), "{name}");
    }
    assert_eq!(tree(&store), before, "the store tree does not change");
}

/// [Durable first]: seed into a new directory writes the header of a new
/// store (format 9, a random node ID and the refs flag, the default hash).
#[test]
fn seed_writes_the_header_first() {
    let dir = seeded();
    let text = std::fs::read_to_string(dir.path().join("store").join(FORMAT_FILE)).unwrap();
    let node = header::parse(&dir.path().join("store"), &text).unwrap().node().expect("a node line");
    assert_eq!(text, header::marker(node));
}

/// [Empty store reads]: stats of an empty store with no header writes
/// nothing.
#[test]
fn an_empty_store_read_writes_nothing() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("segments")).unwrap();
    stats::run_stats(dir.path(), false).unwrap();
    assert!(!dir.path().join(FORMAT_FILE).exists(), "no header is written");
}

/// A command that writes an existing store (gc) refuses a path with no store and makes nothing there.
#[test]
fn a_write_command_on_no_store_makes_nothing() {
    let dir = TempDir::new().unwrap();
    let (missing, empty) = (dir.path().join("missing"), dir.path().join("empty"));
    std::fs::create_dir_all(&empty).unwrap();
    for store in [&missing, &empty] {
        let results = [("gc", gc::gc_report(store, false).map(drop).map_err(|e| e.to_string()))];
        assert_refused(&results, &["failed to load segments: store not found at"]);
    }
    assert!(!missing.exists(), "no directory is made");
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0, "nothing is made");
}
