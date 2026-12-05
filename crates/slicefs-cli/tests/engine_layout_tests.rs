//! The layout of a store on the engine (phase 41, plan 41-12): a new store has
//! the engine spaces and none of the old chunk-store files; FORMAT 10 has the
//! incompat flag `engine`; the hash and the chunk profile of the store reach
//! the front; a store of a format below 10 is refused by its number.

use std::path::Path;

use slicefs_cli::mount::{start, StartArgs};
use slicefs_cli::seed;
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

/// Read a file of the store as a mount does, with no FUSE: start the mount
/// code, look the path up, read it, stop.
fn read_all(store: &Path, paths: &[String]) -> Vec<Vec<u8>> {
    let started = start(store, &StartArgs::default(), None).unwrap();
    let out = paths
        .iter()
        .map(|p| {
            let mut ino = 1;
            let mut attr = None;
            for part in p.split('/') {
                let (i, a) = started.fs.test_lookup(ino, part).unwrap_or_else(|e| panic!("{p}: {e:?}"));
                (ino, attr) = (i, Some(a));
            }
            let size = attr.unwrap().size;
            if size == 0 {
                return Vec::new();
            }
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

fn names(files: &[(String, Vec<u8>)]) -> Vec<String> {
    files.iter().map(|(n, _)| n.clone()).collect()
}

#[test]
fn a_new_store_has_engine_spaces_and_no_old_files() {
    let dir = TempDir::new().unwrap();
    let files = source(dir.path());
    let store = dir.path().join("store");
    seed::run_seed(&store, &dir.path().join("src"), None).unwrap();

    assert!(store.join("pack").is_dir(), "pack/ exists");
    for old in ["packs", "index", "MANIFEST", "TRUST", "gc-tmp", "idx-tmp"] {
        assert!(!store.join(old).exists(), "a new store has no {old}");
    }
    // The engine has files in pack/, and the head log is still in segments/.
    assert!(std::fs::read_dir(store.join("pack")).unwrap().next().is_some(), "pack/ holds the objects");
    assert!(store.join("segments").is_dir());

    // The offline read (the path of a mount, with no FUSE) gives every file.
    let got = read_all(&store, &names(&files));
    for ((name, want), got) in files.iter().zip(&got) {
        assert!(got == want, "{name}: {} bytes read, {} written", got.len(), want.len());
    }
    // Reading the store makes no old-format file either.
    for old in ["packs", "index", "MANIFEST", "TRUST"] {
        assert!(!store.join(old).exists(), "a read made {old}");
    }
}
