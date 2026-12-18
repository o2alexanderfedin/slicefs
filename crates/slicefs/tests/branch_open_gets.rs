//! BOPEN-01, the characterization half, through `App`: what `root create` and a
//! branch open (`BranchLog::open_with`, the open of `mount --branch`) cost in
//! requests on today's code, at about 100 and at about 5,000 packs.
//!
//! The store is a directory with no sync of the files (a test in a temporary
//! folder), behind a user `Backend` that wraps its parts in one
//! `CountingStore`. The `App` has a `VirtualClock`, so no step waits for real
//! time. A file of 5,000 bytes is one chunk, and with `large_object_min` of 4
//! KiB each such chunk is in a pack of its own.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use metadata::names::RefKind;
use slicefs::seed::{SeedOptions, run_seed_opts};
use slicefs::store_create::{Request, create};
use slicefs::{App, Backend, Config, DirBackend, FileSync, HostPlaces, Location, OpenMode, Parts, StoreOpener};
use storage_engine::conformance::VirtualClock;
use storage_engine::conformance::counting::{Counts, CountingStore};
use storage_engine::{BranchLog, Clock, DirHome, OpenOptions, Tuning};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const LIMIT: Duration = Duration::from_secs(300);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// A user backend: the directory backend (no sync of files), whose parts are
/// wrapped in one `CountingStore` that all connects share.
struct CountingBackend {
    counting: Mutex<Option<Arc<CountingStore>>>,
}

impl CountingBackend {
    fn new() -> Arc<CountingBackend> {
        Arc::new(CountingBackend { counting: Mutex::new(None) })
    }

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
        let parts = DirBackend.connect_with(at, home, FileSync::Skip)?;
        let mut held = self.counting.lock().unwrap();
        let counting = held.get_or_insert_with(|| CountingStore::new(parts.packs.clone(), parts.values.clone())).clone();
        Ok(Parts { packs: counting.clone(), values: counting, scratch: parts.scratch })
    }
}

/// One store with about `files` packs of file chunks, and the app on it.
struct World {
    _dir: tempfile::TempDir,
    app: App,
    backend: Arc<CountingBackend>,
    at: Location,
    path: PathBuf,
}

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// `store create`, and a seed of `files` files of 5,000 bytes in the tag `base`.
fn world(files: u64) -> Result<World> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("source");
    for k in 0..files {
        let d = source.join(format!("d{:02}", k / 100));
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join(format!("f{k:05}")), noise(k + 1, 5_000))?;
    }
    let backend = CountingBackend::new();
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::default());
    // An object of 4 KiB or more has a pack of its own: a chunk of a file of
    // 5,000 bytes.
    let tuning = Tuning { large_object_min: 4 << 10, ..Tuning::default() };
    let config = Config::builder().branch("lib").build()?;
    let app = App::builder(config).clock(clock).backend(backend.clone()).tuning(tuning).build()?;
    let path = dir.path().join("store");
    std::fs::create_dir_all(&path)?;
    create(&app, &path, &Request::default())?;
    run_seed_opts(&app, &path, &source, &SeedOptions { name: "base".to_owned(), ..SeedOptions::default() })?;
    let at = Location::Dir(path.clone());
    Ok(World { _dir: dir, app, backend, at, path })
}

/// The counts of `root create` of a new branch.
fn count_root_create(w: &World, name: &str) -> Result<Counts> {
    let counting = w.backend.counting();
    let (made, counts) = counting.count(|| slicefs::roots::create(&w.app, &w.path, Some(name), true).map_err(|e| e.to_string()));
    made?;
    Ok(counts)
}

/// The counts of the open of a branch with `BranchLog::open_with`, the open of
/// `mount --branch`, on a branch that is a clone of the tag `base`.
fn count_branch_open(w: &World, name: &str) -> Result<Counts> {
    slicefs::roots::clone(&w.app, &w.path, "base", Some(name), RefKind::Branch, true).map_err(|e| e.to_string())?;
    let engine = slicefs::open::ref_map(&w.app, &w.path)?
        .list(&[RefKind::Branch])?
        .into_iter()
        .find(|b| b.name() == Some(name))
        .map(|b| b.engine_name)
        .ok_or("the cloned branch is not in the list")?;
    let store = w.app.open_store(&w.at, &OpenMode::bare())?;
    let home = DirHome::with_ids(&w.app.journal_dir(&w.at, None), w.app.host_ids(&w.at, None)?);
    let counting = w.backend.counting();
    let (opened, counts) = counting.count(|| BranchLog::open_with(&store, &engine, &home, &OpenOptions::default()));
    let (writer, log) = opened?;
    drop((writer, log));
    Ok(counts)
}

/// What `eprintln!` shows: one line for a size and a path.
fn show(path: &str, packs: u64, c: &Counts) {
    eprintln!("open-count-app {path} packs={packs} {c:?} requests={}", c.requests());
}

/// Today `root create` and a branch open read the table of each pack, so each
/// count grows with the packs. A store with no store index keeps this read path
/// after the phase (BOPEN-02).
#[test]
fn root_create_and_branch_open_grow_with_packs_today() -> Result<()> {
    let _dog = watchdog("root_create_and_branch_open_grow_with_packs_today", LIMIT);
    let mut seen: Vec<(Counts, Counts)> = Vec::new();
    for files in [100u64, 5_000] {
        let w = world(files)?;
        let packs = w.backend.counting().pack_count()?;
        assert!(packs >= files, "{packs} packs for {files} files");
        let create = count_root_create(&w, "fresh")?;
        let open = count_branch_open(&w, "mnt")?;
        show("root-create", packs, &create);
        show("branch-open", packs, &open);
        for (path, c) in [("root create", &create), ("BranchLog::open_with", &open)] {
            assert!(c.table_reads >= packs, "{path} at {files}: {} table reads, {packs} packs", c.table_reads);
            assert!(c.packs_listed >= packs, "{path} at {files}: {} packs listed, {packs} packs", c.packs_listed);
        }
        seen.push((create, open));
    }
    for (path, small, big) in [("root create", seen[0].0, seen[1].0), ("BranchLog::open_with", seen[0].1, seen[1].1)] {
        assert!(big.pack_gets > small.pack_gets, "{path}: pack GETs {} then {}", small.pack_gets, big.pack_gets);
        assert!(big.table_reads > small.table_reads, "{path}: table reads {} then {}", small.table_reads, big.table_reads);
        assert!(big.packs_listed > small.packs_listed, "{path}: packs listed {} then {}", small.packs_listed, big.packs_listed);
        assert!(big.requests() > small.requests(), "{path}: requests {} then {}", small.requests(), big.requests());
    }
    Ok(())
}
