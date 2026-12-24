//! Seed dedup against base snapshots (D-9 of Phase 49, OBJ-04): a seed with
//! `--dedup-from` looks up each object that the advisory dedup map does not
//! have in the location tables of its base snapshots. So a second seed of a
//! large tree with a small change stores only the changed chunks, the big
//! chunks too.

pub mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chunk_store::ChunkProfile;
use metadata::store::DictMetadataStore;
use slicefs_cli::seed;
use slicefs_traits::metadata::MetadataStore;
use storage_engine::Tuning;
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// `n` xorshift64 bytes from `seed`: they do not compress.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The size of a big file of the tree.
const BIG: usize = 3 << 20;

/// The tree A: 20 files, 8 of them of 3 MiB, the others of 1 to 20 KiB.
fn tree_a() -> Vec<(String, Vec<u8>)> {
    (0..20u64)
        .map(|n| {
            let len = if n % 5 < 2 { BIG } else { 1_000 + (n as usize * 997) % 19_000 };
            (format!("d{}/f{n}.bin", n % 3), noise(len, 0xA000 + n))
        })
        .collect()
}

/// The tree B: A with the middle 64 KiB of the first big file changed.
fn tree_b() -> Vec<(String, Vec<u8>)> {
    let mut files = tree_a();
    let big = files.iter_mut().find(|(_, d)| d.len() == BIG).expect("a big file");
    let mid = BIG / 2 - (32 << 10);
    big.1[mid..mid + (64 << 10)].copy_from_slice(&noise(64 << 10, 0xB000));
    files
}

/// A source directory `dir/<name>` with `files`.
fn source(dir: &Path, name: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
    let root = dir.join(name);
    for (path, data) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    root
}

/// The bytes of the packs of the store.
fn pack_bytes(store: &Path) -> u64 {
    let mut total = 0;
    let mut todo = vec![store.join("pack")];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                todo.push(e.path());
            } else {
                total += m.len();
            }
        }
    }
    total
}

/// The content of the file at `path` (relative) in the tree of the tag `tag`.
fn read_file(app: &slicefs::App, store: &Path, tag: &str, path: &str) -> Vec<u8> {
    let (io, commit) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).unwrap();
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, &commit).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    let mut ino = 1;
    for part in path.split('/') {
        ino = meta.lookup(ino, part).unwrap_or_else(|e| panic!("{path}: {part}: {e}"));
    }
    let manifest = meta.get_manifest(ino).unwrap();
    slicefs_cli::content::get_all(&cs, &manifest[0]).expect("the content reads")
}

/// The seed options with the name `name` and the bases `from`.
fn opts(name: &str, from: &[&str]) -> seed::SeedOptions {
    seed::SeedOptions { name: name.to_owned(), dedup_from: from.iter().map(|f| f.to_string()).collect(), ..seed::SeedOptions::default() }
}

/// Makes a new store with the chunk profile `profile` (`store create`), seeds
/// A as the tag t1, then B with `--dedup-from t1` (the tag: its commit has
/// a snapshot object) and B with no base. Gives the pack bytes of the two seeds of B, and
/// checks that every file of B reads back through both tags.
fn seed_b_twice(tuning: Tuning, profile: Option<ChunkProfile>) -> (u64, u64) {
    let app = common::app_with(tuning);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let (a, b) = (tree_a(), tree_b());
    slicefs_cli::store_create::create(&app, &store, &slicefs_cli::store_create::Request { profile, ..Default::default() }).unwrap();
    seed::run_seed_opts(&app, &store, &source(dir.path(), "a", &a), &opts("t1", &[])).unwrap();
    let src = source(dir.path(), "b", &b);

    let start = pack_bytes(&store);
    seed::run_seed_opts(&app, &store, &src, &opts("with", &["t1"])).unwrap();
    let with = pack_bytes(&store) - start;

    let start = pack_bytes(&store);
    seed::run_seed_opts(&app, &store, &src, &opts("without", &[])).unwrap();
    let without = pack_bytes(&store) - start;

    for tag in ["with", "without"] {
        for (path, data) in &b {
            assert!(read_file(&app, &store, tag, path) == *data, "{path} through the tag {tag}");
        }
    }
    (with, without)
}

/// D-9 (tracer): a second seed of a changed tree with `--dedup-from` stores
/// only the changed chunks and the metadata.
///
/// - The default profile (4/8/32 KiB) with the map: the chunks are of the
///   middle size, so the map (small objects only) has only the small nodes
///   of their packs; the base lookup finds the others.
/// - The same with a map of 0 bytes: the base lookup alone finds them all.
/// - A profile of 1/2/4 MiB with a map of 0 bytes: every chunk is a pack of
///   its own (D-10), and the base lookup finds them.
#[test]
fn a_seed_with_a_base_stores_only_new_chunks() {
    let _dog = common::watchdog("a_seed_with_a_base_stores_only_new_chunks", LIMIT);
    let total: u64 = tree_b().iter().map(|(_, d)| d.len() as u64).sum();
    let no_map = Tuning { dedup_map_bytes: 0, ..Tuning::default() };
    let big = ChunkProfile::new(1 << 20, 2 << 20, 4 << 20).unwrap();
    // The changed chunks of the default profile and the metadata are less
    // than 1 MiB; the changed chunks of the big profile are at most the
    // changed file (3 MiB).
    let cases = [
        ("default profile, map", Tuning::default(), None, 1u64 << 20),
        ("default profile, no map", no_map.clone(), None, 1 << 20),
        ("1/2/4 MiB profile, no map", no_map, Some(big), BIG as u64 + (1 << 20)),
    ];
    for (what, tuning, profile, most) in cases {
        let (with, without) = seed_b_twice(tuning, profile);
        eprintln!("{what}: {with} pack bytes with the base, {without} with no base ({total} bytes of files)");
        assert!(without >= total, "{what}: with no base every file is stored again: {without} of {total} bytes");
        assert!(with <= most, "{what}: with the base only the changed chunks and the metadata are stored: {with} bytes");
    }
}
