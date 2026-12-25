//! BOPEN-01 and BOPEN-03 through `App`: what `root create` and a branch open
//! (`BranchLog::open_with`, the open of `mount --branch`) cost in requests at
//! about 100 and at about 5,000 packs, with no store index (the counts grow)
//! and after one `slicefs gc` (the counts are flat); and a write of a file
//! whose data is already in an old pack, after a lazy branch open.
//!
//! The store is a directory with no sync of the files (a test in a temporary
//! folder), behind a user `Backend` that wraps its parts in one
//! `CountingStore`. The `App` has a `VirtualClock`, so no step waits for real
//! time. A file of 5,000 bytes is one chunk, and with `large_object_min` of 4
//! KiB each such chunk is in a pack of its own.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use metadata::names::RefKind;
use slicefs::gc::{GcOptions, gc_report};
use slicefs::handlers;
use slicefs::mount::StartArgs;
use slicefs::seed::{SeedOptions, run_seed_opts};
use slicefs::store_create::{Request, create};
use slicefs::{App, Backend, Config, DirBackend, FileSync, HostPlaces, Location, OpenMode, Parts, StoreOpener};
use storage::SharedPacks;
use storage_engine::conformance::VirtualClock;
use storage_engine::conformance::counting::{Counts, CountingStore};
use storage_engine::pack_list::{PackListCfg, commit_objects, commit_pack_vec};
use storage_engine::{BranchLog, Clock, DirHome, ObjectId, OpenOptions, Tuning, object_id, read_table};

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
    world_with(files, PackListCfg::default())
}

/// [`world`] with the pages of the pack lists of `pack_list`.
fn world_with(files: u64, pack_list: PackListCfg) -> Result<World> {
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
    let tuning = Tuning { large_object_min: 4 << 10, pack_list, ..Tuning::default() };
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

/// The engine name of the branch `name`.
fn engine_of(w: &World, name: &str) -> Result<String> {
    let engine = slicefs::open::ref_map(&w.app, &w.path)?
        .list(&[RefKind::Branch])?
        .into_iter()
        .find(|b| b.name() == Some(name))
        .map(|b| b.engine_name)
        .ok_or("the branch is not in the list")?;
    Ok(engine)
}

/// The pack list of the head of the branch `name` (D-10), read after the
/// count: the objects that it is made of (one page, or an index and its
/// pages) and its packs.
fn head_list(w: &World, name: &str) -> Result<(u64, u64)> {
    let store = w.app.open_store(&w.at, &OpenMode::bare())?;
    let head = store.branch(&engine_of(w, name)?)?;
    let mut objects = 0;
    commit_objects(&store, &head, &mut |_| objects += 1)?;
    Ok((objects, commit_pack_vec(&store, &head)?.len() as u64))
}

/// The counts of the open of a branch with `BranchLog::open_with`, the open of
/// `mount --branch`, on a branch that is a clone of the tag `base`.
fn count_branch_open(w: &World, name: &str) -> Result<Counts> {
    slicefs::roots::clone(&w.app, &w.path, "base", Some(name), RefKind::Branch, true).map_err(|e| e.to_string())?;
    let engine = engine_of(w, name)?;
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

/// `slicefs gc` on the store of `w`: the report must say that it built the
/// store index, and the gc must keep each pack of the seed (all are live).
fn index_now(w: &World, files: u64) -> Result<String> {
    let report = gc_report(&w.app, &w.path, &GcOptions::default())?;
    let line = report.lines().find(|l| l.starts_with("store index: ")).ok_or("no store index line")?;
    assert!(line.starts_with("store index: built "), "the first gc builds the index: {report}");
    let packs = w.backend.counting().pack_count()?;
    assert!(packs >= files, "the gc keeps the packs of the seed: {packs} packs for {files} files");
    Ok(line.to_owned())
}

/// The counts with the snapshot fields at 0. A put makes one lookup in the
/// store index, and the reads of that lookup depend on where its ID falls:
/// the page of the filter, a false "maybe" of the filter (about 0.9 % of the
/// lookups of a new ID), and the pages of the run. A run that is short is
/// read whole at its open (at about 100 packs), a longer one by pages. The
/// test bounds these reads on their own ([`snap_bound`]).
fn without_snaps(c: &Counts) -> Counts {
    Counts { snap_gets: 0, snap_bytes: 0, ..*c }
}

/// The most snapshot GETs that a counted step may make: one read that the
/// step makes also with no index (a snapshot of the refs), the tail of the
/// filter, the tail and the roots of the run (at most two reads), and for each
/// put a page of the filter, a page of the index of the run, a page of its
/// places and a page of its dictionary. Each read has a fixed size or is in a
/// run of at most the shard target, so the bound does not depend on the packs.
fn snap_bound(c: &Counts) -> u64 {
    4 + 4 * c.puts
}

/// BOPEN-01: after one `slicefs gc`, `root create` and the branch open of
/// `mount --branch` make the same requests at about 100 and at about 5,000
/// packs: no LIST of the packs, and the same value requests (the LIST of the
/// manifest keys, of the delta keys, and of the records of bad copies, which
/// `badcopy_lists` counts on its own). The branch open reads no table and no
/// snapshot object. `root create` reads two small objects that older commits
/// stored, each in its own pack, and the proof of the place that the index
/// gives is a read of the table of that pack: 2 table reads at both sizes.
/// One of the two packs holds the tree nodes of the seed, so its table grows
/// with the files of the seed (not with the count of packs); above 64 KiB a
/// table takes two reads (seen at about 40,000 files). The snapshot GETs of
/// `root create` (pages of a filter or of a run) have a bound that does not
/// depend on the packs. The puts of `root create` are the pack of its new
/// objects, one delta of the store index and the objects of the pack list of
/// its commit; that list has the same count of packs at both sizes (the
/// packs of the new branch), but its count of pages changes from run to run
/// (#764), so the test reads it from the list. The test of the store with no
/// gc stays above: there the counts grow.
#[test]
fn root_create_and_branch_open_are_flat_after_gc() -> Result<()> {
    let _dog = watchdog("root_create_and_branch_open_are_flat_after_gc", LIMIT);
    let mut seen: Vec<(Counts, Counts)> = Vec::new();
    let mut lists: Vec<u64> = Vec::new();
    for files in [100u64, 5_000] {
        let w = world(files)?;
        let line = index_now(&w, files)?;
        let packs = w.backend.counting().pack_count()?;
        eprintln!("open-count-app gc packs={packs} {line}");
        let create = count_root_create(&w, "fresh")?;
        let (list, list_packs) = head_list(&w, "fresh")?;
        let open = count_branch_open(&w, "mnt")?;
        show("root-create-indexed", packs, &create);
        show("branch-open-indexed", packs, &open);
        eprintln!("open-count-app root-create-list packs={packs} list_objects={list} list_packs={list_packs}");
        for (path, c) in [("root create", &create), ("BranchLog::open_with", &open)] {
            assert_eq!((c.pack_lists, c.packs_listed), (0, 0), "{path} at {files}: no LIST of the packs: {c:?}");
            assert_eq!(c.badcopy_lists, 1, "{path} at {files}: one LIST of the records of bad copies: {c:?}");
            assert!(c.snap_gets <= snap_bound(c), "{path} at {files}: {} snapshot GETs for {} puts: {c:?}", c.snap_gets, c.puts);
        }
        // A page of a pack list ends after a pack key whose last bits are 0
        // (one key in 4,096), and a pack key holds the random id of its
        // writer: the list of the 2 packs of the new branch is one page, or
        // two pages and an index (about 1 run in 2,000).
        assert_eq!(create.puts, 2 + list, "root create at {files}: its pack, the delta and {list} objects of the pack list: {create:?}");
        seen.push((Counts { puts: create.puts - list, ..create }, open));
        lists.push(list_packs);
    }
    assert_eq!(lists[0], lists[1], "root create: the pack list of the new branch has the same count of packs at both sizes");
    for (path, small, big) in [("root create", seen[0].0, seen[1].0), ("BranchLog::open_with", seen[0].1, seen[1].1)] {
        assert_eq!(without_snaps(&small), without_snaps(&big), "{path}: the same requests at about 100 and at about 5,000 packs");
    }
    let (open_small, open_big) = (seen[0].1, seen[1].1);
    assert_eq!(open_small, open_big, "BranchLog::open_with: the same counts, field by field");
    assert_eq!((open_big.table_reads, open_big.snap_gets), (0, 0), "the branch open reads no table and no snapshot object: {open_big:?}");
    Ok(())
}

/// #764: with a cut after each pack key (`cut_one_in` 1), the pack list of
/// the commit of `root create` has one page for each pack and an index, on
/// each run. The puts of `root create` are the pack of its new objects, the
/// delta of the store index and these objects: a count of puts that is fixed
/// only for a fixed count of pages.
#[test]
fn root_create_puts_are_its_pack_its_delta_and_its_list() -> Result<()> {
    let _dog = watchdog("root_create_puts_are_its_pack_its_delta_and_its_list", LIMIT);
    let files = 100;
    let w = world_with(files, PackListCfg { cut_one_in: 1, max_entries: 65_536 })?;
    index_now(&w, files)?;
    let create = count_root_create(&w, "fresh")?;
    let (list, packs) = head_list(&w, "fresh")?;
    show("root-create-one-pack-pages", w.backend.counting().pack_count()?, &create);
    assert!(packs >= 2, "the new pack and the old packs that the commit uses: {packs}");
    assert_eq!(list, packs + 1, "one page for each pack, and the index");
    assert_eq!(create.puts, 2 + list, "its pack, the delta and {list} objects of the pack list: {create:?}");
    Ok(())
}

/// The IDs in the tables of the packs `names`, read with the counts off.
fn ids_of(counting: &CountingStore, names: &BTreeSet<storage::PackName>) -> Result<BTreeSet<ObjectId>> {
    let mut ids = BTreeSet::new();
    for name in names {
        ids.extend(read_table(counting, *name)?.entries.into_iter().map(|(id, _)| id));
    }
    Ok(ids)
}

/// The names of all packs of the store, listed with the counts off.
fn pack_names(counting: &CountingStore) -> Result<BTreeSet<storage::PackName>> {
    let mut names = BTreeSet::new();
    counting.each(&mut |l| {
        names.insert(l.name);
        Ok(())
    })?;
    Ok(names)
}

/// A writable mount of the branch `branch` (the open of `mount --branch`)
/// that writes the file `name` with `bytes` at the root and commits at its
/// shutdown. The counts of the whole mount: start, write and commit.
fn write_through_mount(w: &World, branch: &str, name: &str, bytes: &[u8]) -> Result<Counts> {
    let counting = w.backend.counting();
    let args = StartArgs { branch: Some(branch.to_owned()), commit_interval_secs: 0, ..StartArgs::default() };
    let (done, counts) = counting.count(|| -> Result<()> {
        let started = slicefs::mount::start(&w.app, &w.path, &args, None).map_err(|e| format!("mount: {e}"))?;
        let fs = &started.fs;
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            return Err(format!("create {name}").into());
        };
        let wrote = matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(n) if n as usize == bytes.len());
        let released = matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok);
        let down = started.fs.shutdown();
        started.stop();
        if !(wrote && released && down) {
            return Err(format!("{name}: write {wrote}, release {released}, final commit {down}").into());
        }
        Ok(())
    });
    done?;
    Ok(counts)
}

/// BOPEN-03: on the store of about 5,000 packs with its index, a mount of a
/// branch (a lazy open: it reads no table at its start) writes a file whose
/// bytes are those of a file of the seed, and commits. The commit adds packs
/// for the new tree nodes and the commit object, so the test does not compare
/// the pack count. It checks the IDs: the chunk of the file is in an old
/// pack, and no ID in the packs that the write added is in an old pack (no
/// object is stored again). In the whole mount (start, write, commit) no LIST
/// of the packs runs, so the index found the old copy (a full read would also
/// find it). Control: a file of new bytes adds a pack that has its chunk.
#[test]
fn a_duplicate_file_after_a_lazy_open_adds_no_pack() -> Result<()> {
    let _dog = watchdog("a_duplicate_file_after_a_lazy_open_adds_no_pack", LIMIT);
    let files = 5_000;
    let w = world(files)?;
    index_now(&w, files)?;
    slicefs::roots::clone(&w.app, &w.path, "base", Some("dup"), RefKind::Branch, true).map_err(|e| e.to_string())?;
    let counting = w.backend.counting();
    let old_names = pack_names(&counting)?;
    let old_ids = ids_of(&counting, &old_names)?;

    // The chunk of the file `d43/f04321` of the seed: one chunk of 5,000 bytes.
    let dup = noise(4_322, 5_000);
    let dup_id = object_id(&dup);
    assert!(old_ids.contains(&dup_id), "the chunk of the seed file is in an old pack");

    let counts = write_through_mount(&w, "dup", "dup.bin", &dup)?;
    show("duplicate-write", old_names.len() as u64, &counts);
    assert_eq!((counts.pack_lists, counts.packs_listed), (0, 0), "no full read of the packs: {counts:?}");
    // A full read reads about 5,000 tables; the mount reads a few, each the
    // proof of a hit of the index.
    assert!(counts.table_reads <= 32, "a few table reads: {counts:?}");
    let names = pack_names(&counting)?;
    let added: BTreeSet<_> = names.difference(&old_names).copied().collect();
    assert!(!added.is_empty(), "the commit wrote its tree nodes");
    assert!(old_names.is_subset(&names), "no old pack is gone");
    let added_ids = ids_of(&counting, &added)?;
    assert!(!added_ids.contains(&dup_id), "the duplicate chunk is not stored again");
    let again: Vec<_> = added_ids.intersection(&old_ids).collect();
    assert!(again.is_empty(), "no object of an old pack is stored again: {again:?}");

    // Control: new bytes give a new chunk in a new pack.
    let fresh = noise(999_999, 5_000);
    let fresh_id = object_id(&fresh);
    assert!(!old_ids.contains(&fresh_id), "the control chunk is new");
    write_through_mount(&w, "dup", "fresh.bin", &fresh)?;
    let after = pack_names(&counting)?;
    let added: BTreeSet<_> = after.difference(&names).copied().collect();
    assert!(ids_of(&counting, &added)?.contains(&fresh_id), "a new chunk is in a new pack");
    Ok(())
}

/// The bytes of the files `paths` (relative to the root, `/` between parts)
/// of the branch `branch`, read through a mount of it (the open of
/// `mount --branch`) that changes nothing.
fn read_through_mount(w: &World, branch: &str, files: &std::collections::BTreeMap<String, Vec<u8>>) -> Result<()> {
    let args = StartArgs { branch: Some(branch.to_owned()), commit_interval_secs: 0, ..StartArgs::default() };
    let started = slicefs::mount::start(&w.app, &w.path, &args, None).map_err(|e| format!("mount: {e}"))?;
    let fs = &started.fs;
    let mut bad = Vec::new();
    for (path, bytes) in files {
        let mut ino = 1;
        for part in path.split('/') {
            match handlers::handle_lookup(fs, ino, part) {
                handlers::EntryResult::Ok(child, _) => ino = child,
                handlers::EntryResult::Error(e) => {
                    bad.push(format!("{path}: lookup errno {e}"));
                    ino = 0;
                    break;
                }
            }
        }
        if ino == 0 {
            continue;
        }
        let handlers::OpenResult::Ok(fh, _) = handlers::handle_open(fs, ino, libc::O_RDONLY) else {
            bad.push(format!("{path}: open"));
            continue;
        };
        match handlers::handle_read_fh(fs, ino, fh, 0, bytes.len() as u32 + 1) {
            handlers::DataResult::Ok(got) if got == *bytes => {}
            handlers::DataResult::Ok(got) => bad.push(format!("{path}: {} bytes differ from {}", got.len(), bytes.len())),
            handlers::DataResult::Error(e) => bad.push(format!("{path}: read errno {e}")),
        }
        let _ = handlers::handle_release(fs, ino, fh);
    }
    let down = started.fs.shutdown();
    started.stop();
    if !bad.is_empty() || !down {
        return Err(format!("reads of {branch}: {} bad (first {:?}), shutdown {down}", bad.len(), bad.first()).into());
    }
    Ok(())
}

/// A writable mount of `branch` that writes the files `add` at the root and
/// unlinks the root files `remove`, and commits at its shutdown.
fn change_through_mount(w: &World, branch: &str, add: &[(String, Vec<u8>)], remove: &[String]) -> Result<()> {
    let args = StartArgs { branch: Some(branch.to_owned()), commit_interval_secs: 0, ..StartArgs::default() };
    let started = slicefs::mount::start(&w.app, &w.path, &args, None).map_err(|e| format!("mount: {e}"))?;
    let fs = &started.fs;
    let mut ok = true;
    for (name, bytes) in add {
        let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
            return Err(format!("create {name}").into());
        };
        ok &= matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(n) if n as usize == bytes.len());
        ok &= matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok);
    }
    for name in remove {
        ok &= matches!(handlers::handle_unlink(fs, 1, name), handlers::EmptyResult::Ok);
    }
    let down = started.fs.shutdown();
    started.stop();
    if !(ok && down) {
        return Err(format!("changes of {branch}: ok {ok}, final commit {down}").into());
    }
    Ok(())
}

/// The packs of each page of a pack list.
type Pages = Vec<Vec<storage::PackName>>;

/// The packs of the head of the branch `name`, the pages of its list, and
/// the pages of a new build of these packs by the cut rule alone.
fn head_pages(w: &World, name: &str, cfg: PackListCfg) -> Result<(Vec<storage::PackName>, Pages, Pages)> {
    let store = w.app.open_store(&w.at, &OpenMode::bare())?;
    let head = store.branch(&engine_of(w, name)?)?;
    let packs = commit_pack_vec(&store, &head)?;
    let mut pages = Vec::new();
    if let Some(list) = head.list {
        let mut r = storage_engine::pack_list::ListReader::open(&store, list)?;
        while let Some(p) = r.next_page()? {
            pages.push(p);
        }
    }
    let mut model = Vec::new();
    let mut page = Vec::new();
    for p in &packs {
        page.push(*p);
        if cfg.cut(&p.key) || page.len() >= cfg.max_entries {
            model.push(std::mem::take(&mut page));
        }
    }
    if !page.is_empty() {
        model.push(page);
    }
    Ok((packs, pages, model))
}

/// #836 end to end, through `App`: a store whose pack lists have small pages
/// (one cut key in 8, at most 8 packs a page, so about one page in three ends
/// at `max_entries`), a seed of 300 files (a pack each), and a branch of it.
/// Six mounts of the branch each write new files and unlink some files of
/// the mounts before, and commit; `slicefs gc` runs after the third and at
/// the end, and one more mount commits after the last gc.
/// After each step a new mount reads every file back byte for byte, the
/// list of the head is in order with the pages of a new build, and the
/// commit wrote only the list pages that changed and the index. At the end `scrub` finds the store clean, and the
/// reads pass again.
#[test]
fn small_list_pages_survive_commits_gc_scrub_and_remounts() -> Result<()> {
    let _dog = watchdog("small_list_pages_survive_commits_gc_scrub_and_remounts", LIMIT);
    let cfg = PackListCfg { cut_one_in: 8, max_entries: 8 };
    let files = 300u64;
    let w = world_with(files, cfg)?;
    slicefs::roots::clone(&w.app, &w.path, "base", Some("work"), RefKind::Branch, true).map_err(|e| e.to_string())?;
    let mut want: std::collections::BTreeMap<String, Vec<u8>> = (0..files)
        .map(|k| (format!("d{:02}/f{k:05}", k / 100), noise(k + 1, 5_000)))
        .collect();
    let mut ours: Vec<String> = Vec::new();
    let mut next = 1_000_000u64;
    // The list objects and the pages of the last head.
    type Seen = (BTreeSet<storage::SnapName>, BTreeSet<Vec<storage::PackName>>);
    let last: Mutex<Option<Seen>> = Mutex::new(None);
    let check = |want: &std::collections::BTreeMap<String, Vec<u8>>, at: &str| -> Result<()> {
        read_through_mount(&w, "work", want).map_err(|e| format!("{at}: {e}"))?;
        {
            // The list objects that this head names and the last did not are
            // its pages whose packs are not a page of the last list, and the
            // index (D-10, #836).
            let store = w.app.open_store(&w.at, &OpenMode::bare())?;
            let head = store.branch(&engine_of(&w, "work")?)?;
            let mut objs = BTreeSet::new();
            commit_objects(&store, &head, &mut |n| {
                objs.insert(n);
            })?;
            let (_, pages, _) = head_pages(&w, "work", cfg)?;
            let page_set: BTreeSet<Vec<storage::PackName>> = pages.iter().cloned().collect();
            let mut held = last.lock().unwrap();
            if let Some((old_objs, old_pages)) = held.as_ref() {
                let new = objs.difference(old_objs).count();
                let fresh = pages.iter().filter(|p| !old_pages.contains(*p)).count() + usize::from(pages.len() > 1 && new > 0);
                assert_eq!(new, fresh, "{at}: the commit wrote a list page that did not change");
            }
            *held = Some((objs, page_set));
        }
        let (packs, pages, model) = head_pages(&w, "work", cfg)?;
        assert_eq!(pages, model, "{at}: the pages of a new build");
        assert!(packs.windows(2).all(|p| p[0].key < p[1].key), "{at}: the list is in order, each pack once");
        let stored = pack_names(&w.backend.counting())?;
        // A list can name a pack that a gc freed (it held no live object),
        // and today no later commit removes it (#838): the reads above are the
        // check that no pack of a live file is gone.
        let gone = packs.iter().filter(|p| !stored.contains(p)).count();
        let forced = pages.iter().take(pages.len().saturating_sub(1)).filter(|p| !cfg.cut(&p.last().unwrap().key)).count();
        eprintln!("e2e small pages {at}: {} packs, {} pages, {forced} at max_entries, {gone} freed packs still named", packs.len(), pages.len());
        Ok(())
    };
    check(&want, "the clone")?;
    for k in 0..6u64 {
        let add: Vec<(String, Vec<u8>)> = (0..40)
            .map(|_| {
                next += 1;
                (format!("n{next}"), noise(next, 5_000))
            })
            .collect();
        // Every third file of the mounts before goes.
        let remove: Vec<String> = ours.iter().enumerate().filter(|(i, _)| (*i as u64 + k).is_multiple_of(3)).map(|(_, n)| n.clone()).collect();
        change_through_mount(&w, "work", &add, &remove)?;
        for n in &remove {
            want.remove(n);
            ours.retain(|o| o != n);
        }
        for (n, b) in add {
            ours.push(n.clone());
            want.insert(n, b);
        }
        check(&want, &format!("mount {k}"))?;
        if k == 2 {
            gc_report(&w.app, &w.path, &GcOptions::default())?;
            check(&want, &format!("gc after mount {k}"))?;
        }
    }
    gc_report(&w.app, &w.path, &GcOptions::default())?;
    check(&want, "the last gc")?;
    let report = slicefs::scrub::scrub(&w.app, &w.path, false)?;
    assert!(report.is_clean(), "scrub: {report:?}");
    // A commit after the last gc, then every file again.
    change_through_mount(&w, "work", &[("last".to_owned(), noise(7, 5_000))], &[ours[0].clone()])?;
    want.remove(&ours[0]);
    want.insert("last".to_owned(), noise(7, 5_000));
    check(&want, "after scrub")?;
    Ok(())
}
