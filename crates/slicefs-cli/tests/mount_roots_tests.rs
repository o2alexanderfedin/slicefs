//! Tests of `slicefs mount --root` (MNT-01, MNT-03). The mounts run in the
//! test process through `slicefs_cli::mount::start` and `Started::stop`:
//! nothing is mounted on the host. A crash is `flush_wal` and then `stop`
//! with no `shutdown` (no commit runs, the write log stays, as after a
//! `kill -9`). A clean unmount is `shutdown` and then `stop`. A test never
//! leaks a `Started`: a leaked store lock would block the next `start`.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use metadata::registry::RefId;
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, Started, StartArgs};
use slicefs_cli::roots::RootLock;
use slicefs_cli::seed::run_seed;
use slicefs_cli::content;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

/// A seeded store with one small file `a.txt`. Returns the folder that
/// holds it, the store and the ID of its branch `main`.
fn seeded() -> (TempDir, PathBuf, RefId) {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    let store = dir.path().join("store");
    run_seed(&store, &src, None).unwrap();
    let main = head(&store).owner;
    (dir, store, main)
}

/// The scan of `store`.
fn scan(store: &Path) -> metadata::segment::StoreState {
    metadata::segment::scan_store(&store.join("segments")).unwrap()
}

/// The head of the committed state of `store`.
fn head(store: &Path) -> metadata::segment::Head {
    scan(store).head.expect("a committed head")
}

/// The names and sizes of the segment files of `store`.
fn segment_listing(store: &Path) -> Vec<(String, u64)> {
    common::segment_paths(store)
        .into_iter()
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::metadata(&p).unwrap().len()))
        .collect()
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

/// `slicefs root <sub> <store> <extra...>`.
fn root(sub: &str, store: &Path, extra: &[&str]) -> Output {
    let mut args: Vec<&std::ffi::OsStr> = vec!["root".as_ref(), sub.as_ref(), store.as_os_str()];
    args.extend(extra.iter().map(|a| -> &std::ffi::OsStr { a.as_ref() }));
    slicefs(&args)
}

/// `root clone <store> <source> [--kind tag] --name <name>`: the new ID.
fn clone_ref(store: &Path, source: &str, name: &str, kind: Option<&str>) -> RefId {
    let mut extra = vec![source, "--name", name];
    if let Some(kind) = kind {
        extra.extend(["--kind", kind]);
    }
    let out = root("clone", store, &extra);
    assert!(out.status.success(), "root clone failed: {}", String::from_utf8_lossy(&out.stderr));
    RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).expect("a ref ID")
}

/// A new branch `name` cloned from `main`.
fn clone_branch(store: &Path, name: &str) -> RefId {
    clone_ref(store, "main", name, None)
}

/// The tree of the commit `commit`, as a read-only metadata store.
fn tree_of(cs: &Arc<chunk_store::ChunkStore>, store: &Path, commit: &ObjectKey) -> metadata::store::DictMetadataStore {
    let mut io = metadata::store_io::NodeReader(Arc::clone(cs));
    let tree = metadata::commit::read_commit(&mut io, commit).unwrap_or_else(|e| panic!("commit {}: {e}", commit.to_hex())).tree;
    let sio = Arc::new(Mutex::new(metadata::store_io::StoreIo::new(store, Arc::clone(cs))));
    metadata::store::DictMetadataStore::load_from_root(sio, &tree).unwrap()
}

/// The bytes of the file `name` in the tree of the commit `commit`, read from
/// disk (`None` when the file or its content is gone).
fn file_in(store: &Path, commit: &ObjectKey, name: &str) -> Option<Vec<u8>> {
    let cs = content::open_read_only(store).unwrap();
    let meta = tree_of(&cs, store, commit);
    let ino = meta.lookup(1, name).ok()?;
    let manifest = meta.get_manifest(ino).ok()?;
    content::get_all(&cs, &manifest[0])
}

/// The target of the ref `id` in the registry of `store`.
fn target_of(store: &Path, id: &RefId) -> ObjectKey {
    scan(store).registry.get(id).expect("the ref is in the registry").target
}

/// Create `name` in the root directory with `bytes`, through the request
/// handlers (they log each request).
fn write_file(fs: &SliceFsFilesystem, name: &str, bytes: &[u8]) {
    let (ino, fh) = match handlers::handle_create(fs, 1, name, 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
        handlers::CreateResult::Ok(ino, fh, _) => (ino, fh),
        _ => panic!("create {name}"),
    };
    assert!(matches!(handlers::handle_write(fs, fh, 0, bytes), handlers::WriteResult::Ok(_)), "write {name}");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release {name}");
}

/// True when the root directory of the mount shows `name`.
fn sees(fs: &SliceFsFilesystem, name: &str) -> bool {
    matches!(handlers::handle_lookup(fs, 1, name), handlers::EntryResult::Ok(..))
}

/// The bytes of the file `name` of the root directory, read through the
/// request handlers in blocks (`None` when the mount has no such file).
fn read_all(fs: &SliceFsFilesystem, name: &str) -> Option<Vec<u8>> {
    let ino = match handlers::handle_lookup(fs, 1, name) {
        handlers::EntryResult::Ok(ino, _) => ino,
        _ => return None,
    };
    let mut out = Vec::new();
    loop {
        match handlers::handle_read(fs, ino, out.len() as u64, 65_536) {
            handlers::DataResult::Ok(block) if block.is_empty() => return Some(out),
            handlers::DataResult::Ok(block) => out.extend_from_slice(&block),
            handlers::DataResult::Error(e) => panic!("read {name}: errno {e}"),
        }
    }
}

/// A crash: sync the write log, then stop with no `shutdown`.
fn crash(started: Started) {
    started.fs.meta().flush_wal().unwrap();
    started.stop();
}

/// A clean unmount: `shutdown` (the final commit), then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the final commit must work");
    started.stop();
}

/// Research assumption A5, confirmed first: `stop` with no `shutdown` commits
/// nothing and leaves the write log of a `kill -9`. Every crash test of the
/// phase rests on it.
#[test]
fn stop_without_shutdown_leaves_the_write_log() {
    let (_dir, store, main) = seeded();
    let before = head(&store);

    let started = start(&store, &StartArgs::default(), None).unwrap();
    write_file(&started.fs, "crash.txt", b"written before the crash");
    crash(started);

    let state = scan(&store);
    assert!(!state.log.is_empty(), "the stop with no shutdown must leave the write log");
    let after = state.head.unwrap();
    assert_eq!((after.owner, after.commit), (main, before.commit), "no commit ran");
    assert!(!store.join("mount.lock").exists(), "the drop of stop removes mount.lock (a kill -9 would not)");

    let started = start(&store, &StartArgs::default(), None).unwrap();
    assert!(sees(&started.fs, "crash.txt"), "the replay brings the file back");
    unmount(started);
    let tip = head(&store);
    assert_eq!(file_in(&store, &tip.commit, "crash.txt").as_deref(), Some(&b"written before the crash"[..]));
}

/// `start` of `store` with `--root root` (`None`: no `--root`). The mount
/// must start.
fn start_on(store: &Path, root: Option<&str>) -> Started {
    let args = StartArgs { root: root.map(str::to_string), ..StartArgs::default() };
    start(store, &args, None).unwrap_or_else(|e| panic!("start --root {root:?}: {e}"))
}

/// The error text of a `start` that must be refused.
fn start_error(store: &Path, root: Option<&str>) -> String {
    let args = StartArgs { root: root.map(str::to_string), ..StartArgs::default() };
    match start(store, &args, None) {
        Ok(started) => {
            started.stop();
            panic!("start --root {root:?} must be refused");
        }
        Err(e) => e.to_string(),
    }
}

/// MNT-01, tracer: `--root dev` mounts the branch `dev` writable. The mount
/// owns it (the file system, the lock of the ref and the head of the scan),
/// and a write moves only `dev`.
#[test]
fn mounts_the_named_branch() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let main_target = target_of(&store, &main);
    let dev_target = target_of(&store, &dev);

    let started = start_on(&store, Some("dev"));
    assert_eq!(started.fs.meta().owner(), dev);
    assert!(RootLock::is_held(&store, &dev), "the mount holds the lock of dev");
    assert!(!RootLock::is_held(&store, &main), "the mount does not hold the lock of main");
    let state = scan(&store);
    let h = state.head.unwrap();
    assert_eq!((h.owner, h.commit), (dev, dev_target), "the switch record names dev right after the start");
    assert!(state.log.is_empty());

    write_file(&started.fs, "dev.txt", b"only on dev");
    unmount(started);

    let moved = target_of(&store, &dev);
    assert_ne!(moved, dev_target, "the commit of the mount moved dev");
    assert_eq!(file_in(&store, &moved, "dev.txt").as_deref(), Some(&b"only on dev"[..]));
    assert_eq!(target_of(&store, &main), main_target, "main did not move");
    assert_eq!(file_in(&store, &main_target, "dev.txt"), None);
    assert_eq!(file_in(&store, &main_target, "a.txt").as_deref(), Some(&b"hello"[..]));
}

/// MNT-03: the switch record is written before the write log of the mount,
/// so a crash on `dev` leaves a log that the scan gives to `dev`, and the
/// next start of `dev` replays it onto `dev`.
#[test]
fn the_log_after_a_switch_belongs_to_the_new_owner() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    assert_eq!(head(&store).owner, main, "the head belongs to main before the mount");

    let started = start_on(&store, Some("dev"));
    write_file(&started.fs, "x.txt", b"written on dev");
    crash(started);

    let state = scan(&store);
    assert!(!state.log.is_empty(), "the crash left a log");
    assert_eq!(state.head.unwrap().owner, dev, "the log belongs to dev, not to main");

    let started = start_on(&store, Some("dev"));
    assert!(sees(&started.fs, "x.txt"), "the replay brings x.txt back on dev");
    unmount(started);
    let dev_target = target_of(&store, &dev);
    assert_eq!(file_in(&store, &dev_target, "x.txt").as_deref(), Some(&b"written on dev"[..]));
    assert_eq!(file_in(&store, &target_of(&store, &main), "x.txt"), None, "main has no x.txt");
}

/// Pseudo random bytes (a fixed LCG), so that the chunker cuts them into more
/// than one chunk and the content does not dedup into one object.
fn pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (x >> 33) as u8
        })
        .collect()
}

/// MNT-03, SC2: a crash on `dev`, then a start of `main`. The mount first
/// replays the write log onto `dev` and commits it (the target of `dev`
/// moves), then switches to `main`. Nothing is lost, nothing reaches `main`,
/// and the log is gone before the first request of the mount.
#[test]
fn crash_on_b_then_mount_a_replays_onto_b() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let bytes = pseudo_random(300 * 1024, 7);

    let started = start_on(&store, Some("dev"));
    write_file(&started.fs, "b.bin", &bytes);
    crash(started);
    let state = scan(&store);
    assert!(!state.log.is_empty(), "the crash left a log");
    assert_eq!(state.head.unwrap().owner, dev, "the log belongs to dev");
    let m = target_of(&store, &main);
    let d = target_of(&store, &dev);

    let started = start_on(&store, Some("main"));
    assert!(!sees(&started.fs, "b.bin"), "main does not show a write of dev");
    assert!(sees(&started.fs, "a.txt"));
    let state = scan(&store);
    let h = state.head.as_ref().unwrap();
    assert_eq!((h.owner, h.commit), (main, m), "the mount of main owns the head, main is unchanged");
    assert!(state.log.is_empty(), "no record of dev is left in the log of main");
    assert_eq!(state.registry.get(&main).unwrap().target, m, "the target of main did not move");
    let d_after = state.registry.get(&dev).unwrap().target;
    assert_ne!(d_after, d, "the replay commit moved the target of dev");
    unmount(started);

    assert_eq!(file_in(&store, &d_after, "b.bin").as_deref(), Some(&bytes[..]), "dev has every write");
    assert_eq!(file_in(&store, &d_after, "a.txt").as_deref(), Some(&b"hello"[..]));
    assert_eq!(file_in(&store, &m, "b.bin"), None, "main has no write of dev");
    assert_eq!(file_in(&store, &target_of(&store, &main), "b.bin"), None, "main has no write of dev after its unmount");

    let started = start_on(&store, Some("dev"));
    assert_eq!(read_all(&started.fs, "b.bin").as_deref(), Some(&bytes[..]), "a later mount of dev reads the same 300 KiB");
    unmount(started);
}

/// MNT-03, the crash matrix: (crashed ref, requested ref) for `main` and
/// `dev`. In each case the crash leaves a write on the crashed ref, and the
/// start of the requested ref must put that write on the crashed ref and on no
/// other: the file is in the committed tree of the crashed ref, the mount shows
/// it only when it mounts the crashed ref, the head owner is the mounted ref
/// with an empty log, and every other ref keeps its target.
#[test]
fn crash_matrix() {
    // (crashed, requested, mounted): `None` requests the default branch.
    let cases: [(&str, Option<&str>, &str); 4] =
        [("dev", Some("main"), "main"), ("dev", Some("dev"), "dev"), ("dev", None, "main"), ("main", Some("dev"), "dev")];
    for (i, (crashed, requested, mounted)) in cases.into_iter().enumerate() {
        let case = format!("{crashed}->{}", requested.unwrap_or("default"));
        let file = format!("case{i}.bin");
        let bytes = pseudo_random(40 * 1024 + i, 100 + i as u64);

        let (_dir, store, main) = seeded();
        let dev = clone_branch(&store, "dev");
        let id_of = |name: &str| if name == "main" { main } else { dev };
        let before: Vec<(RefId, ObjectKey)> = [main, dev].iter().map(|id| (*id, target_of(&store, id))).collect();

        let started = start_on(&store, Some(crashed));
        write_file(&started.fs, &file, &bytes);
        crash(started);
        assert!(!scan(&store).log.is_empty(), "{case}: the crash left a log");

        let started = start_on(&store, requested);
        let state = scan(&store);
        let h = state.head.as_ref().unwrap();
        assert_eq!(h.owner, id_of(mounted), "{case}: the head owner is the mounted ref");
        assert!(state.log.is_empty(), "{case}: the log is empty after the start");
        assert_eq!(started.fs.meta().owner(), id_of(mounted), "{case}");
        assert_eq!(sees(&started.fs, &file), mounted == crashed, "{case}: the mount shows the write only when it mounts the crashed ref");
        if mounted == crashed {
            assert_eq!(read_all(&started.fs, &file).as_deref(), Some(&bytes[..]), "{case}: the mount reads the write back");
        }
        let targets: Vec<(RefId, ObjectKey)> = [main, dev].iter().map(|id| (*id, state.registry.get(id).unwrap().target)).collect();
        for ((id, was), (_, now)) in before.iter().zip(&targets) {
            if *id != id_of(crashed) {
                assert_eq!(was, now, "{case}: the target of {id} did not change");
            }
        }
        unmount(started);

        let crashed_target = target_of(&store, &id_of(crashed));
        assert_eq!(file_in(&store, &crashed_target, &file).as_deref(), Some(&bytes[..]), "{case}: the crashed ref has the write");
        let other = if crashed == "main" { dev } else { main };
        let other_before = before.iter().find(|(id, _)| *id == other).unwrap().1;
        assert_eq!(file_in(&store, &other_before, &file), None, "{case}: the other ref has no write");
        assert_eq!(file_in(&store, &target_of(&store, &other), &file), None, "{case}: the other ref has no write after the unmount");
    }
}

/// MNT-03 and WR-02 together: a crash on a head that no ref names leaves a log
/// with owner NIL. The next start replays it onto that head and commits, then
/// the rescue keeps the replayed commit as a temporary branch before the switch
/// to the default branch. Nothing is lost, and the default branch is unchanged.
#[test]
fn a_detached_head_with_a_log_is_replayed_then_kept() {
    let (_dir, store, _main) = seeded();
    let (dev, old_head) = detach_head(&store);
    let dev_target = target_of(&store, &dev);

    // A crash on the detached head, made with the library: a mount cannot open
    // a head that no ref names. Flush the write log, then drop with no commit.
    {
        let io = Arc::new(Mutex::new(content::store_io(&store).unwrap()));
        let mut meta = common::load_attached(&store, io.clone());
        assert_eq!(meta.owner(), RefId::NIL);
        meta.set_wal(metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, &store, next_segment(&store)).unwrap());
        let fs = SliceFsFilesystem::new(meta, io, Some(store.clone()));
        write_file(&fs, "pending.txt", b"written on the detached head");
        fs.meta().flush_wal().unwrap();
    }
    let state = scan(&store);
    assert!(!state.log.is_empty(), "the crash left a log");
    assert_eq!(state.head.unwrap().owner, RefId::NIL, "the log belongs to the detached head");

    let started = start_on(&store, None);
    assert_eq!(started.fs.meta().owner(), dev);
    assert!(!sees(&started.fs, "pending.txt"), "the default branch does not show the write");
    let state = scan(&store);
    assert!(state.log.is_empty());
    assert_eq!(state.head.unwrap().owner, dev);
    assert_eq!(state.registry.get(&dev).unwrap().target, dev_target, "the default branch is unchanged");
    let temps = refs_of_kind(&store, metadata::registry::RefKind::Temp);
    assert_eq!(temps.len(), 1, "the rescue kept the replayed head");
    assert_ne!(temps[0].target, old_head, "it is the replayed commit, not the old head");
    let kept = temps[0].target;
    assert!(temps[0].props.contains_key("expires"), "the rescue ref has an end time");
    unmount(started);
    assert_eq!(file_in(&store, &kept, "pending.txt").as_deref(), Some(&b"written on the detached head"[..]));
    assert_eq!(file_in(&store, &kept, "a.txt").as_deref(), Some(&b"hello"[..]));
    assert_eq!(file_in(&store, &target_of(&store, &dev), "pending.txt"), None);
}

// ── Crash points of the start (34-03 task 3) ─────────────────────────────────

/// A crash after the recovery commit and before any switch: `start` of `dev`
/// recovers its own log (no switch is needed) and the process dies with no
/// write. The store has owner `dev` and an empty log. The next start, of
/// `main`, switches; `dev` keeps the write, `main` is unchanged.
#[test]
fn crash_after_the_recovery_commit() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let main_target = target_of(&store, &main);
    let started = start_on(&store, Some("dev"));
    write_file(&started.fs, "w.txt", b"written on dev");
    crash(started);

    let started = start_on(&store, Some("dev"));
    started.stop();
    let state = scan(&store);
    assert_eq!(state.head.as_ref().unwrap().owner, dev);
    assert!(state.log.is_empty(), "the recovery commit closed the log");
    let dev_target = state.registry.get(&dev).unwrap().target;
    assert_eq!(file_in(&store, &dev_target, "w.txt").as_deref(), Some(&b"written on dev"[..]), "the recovery commit kept the write");

    let started = start_on(&store, Some("main"));
    assert!(!sees(&started.fs, "w.txt"));
    assert_eq!(scan(&store).head.unwrap().owner, main);
    unmount(started);
    assert_eq!(target_of(&store, &dev), dev_target, "dev is unchanged by the switch");
    assert_eq!(file_in(&store, &target_of(&store, &dev), "w.txt").as_deref(), Some(&b"written on dev"[..]));
    assert_eq!(file_in(&store, &main_target, "w.txt"), None);
    assert_eq!(file_in(&store, &target_of(&store, &main), "w.txt"), None);
}

/// A crash while the switch record is written leaves a temp file that no
/// loader reads. The scan gives the old head; the next start removes the file
/// and switches.
#[test]
fn a_torn_switch_leaves_the_old_head() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    // One temp file has the name that the next switch uses (it is replaced),
    // one has another name (only the removal of stale files deletes it).
    let suffix = metadata::segment::switch::SWITCH_TMP_SUFFIX;
    let tmp = store.join("segments").join(format!("segment-{:06}{suffix}", next_segment(&store)));
    let tmp_far = store.join("segments").join(format!("segment-{:06}{suffix}", next_segment(&store) + 3));
    for t in [&tmp, &tmp_far] {
        std::fs::write(t, b"junk bytes of a switch that did not end").unwrap();
    }

    let state = scan(&store);
    assert_eq!(state.head.as_ref().unwrap().owner, main, "the scan gives the old head");
    assert!(state.log.is_empty());

    let started = start_on(&store, Some("dev"));
    assert!(!tmp.exists() && !tmp_far.exists(), "the start removed the stale temp files");
    assert_eq!(started.fs.meta().owner(), dev);
    assert_eq!(scan(&store).head.unwrap().owner, dev);
    unmount(started);
}

/// A crash right after the switch, before any request: the store has owner
/// `dev` and an empty log; the next start of `main` works and `main` is
/// unchanged.
#[test]
fn crash_right_after_the_switch() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let main_target = target_of(&store, &main);

    let started = start_on(&store, Some("dev"));
    started.stop();
    let state = scan(&store);
    assert_eq!(state.head.as_ref().unwrap().owner, dev);
    assert!(state.log.is_empty());

    let started = start_on(&store, Some("main"));
    let h = scan(&store).head.unwrap();
    assert_eq!((h.owner, h.commit), (main, main_target));
    assert!(sees(&started.fs, "a.txt"));
    unmount(started);
    assert_eq!(file_in(&store, &target_of(&store, &main), "a.txt").as_deref(), Some(&b"hello"[..]));
}

/// An offline command beside a pending log: `root create` writes a synced
/// ref record and runs no commit. The recovery then commits a registry that
/// has the new ref, so the ref survives, and the write stays on `dev`.
#[test]
fn an_offline_ref_beside_a_log_then_mount_another_ref() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let main_target = target_of(&store, &main);
    let started = start_on(&store, Some("dev"));
    write_file(&started.fs, "w.txt", b"written on dev");
    crash(started);

    let late = create_named(&store, "late");
    assert!(!scan(&store).log.is_empty(), "the offline command did not cut the log");

    let started = start_on(&store, Some("main"));
    let state = scan(&store);
    assert!(state.registry.get(&late).is_some(), "the ref made beside the log survives");
    assert!(state.log.is_empty());
    assert_eq!(state.registry.get(&main).unwrap().target, main_target);
    unmount(started);
    assert!(scan(&store).registry.get(&late).is_some());
    assert_eq!(file_in(&store, &target_of(&store, &dev), "w.txt").as_deref(), Some(&b"written on dev"[..]));
    assert_eq!(file_in(&store, &target_of(&store, &main), "w.txt"), None);
}

/// The switch record does not depend on the write-log mode: with `no-wal` the
/// start still names the mounted ref as the owner of the head.
#[test]
fn the_switch_runs_under_no_wal() {
    let (_dir, store, _main) = seeded();
    let dev = clone_branch(&store, "dev");
    let args = StartArgs { wal_strategy: Some("no-wal".to_owned()), root: Some("dev".to_owned()), ..StartArgs::default() };
    let started = start(&store, &args, None).unwrap();
    assert_eq!(scan(&store).head.unwrap().owner, dev);
    assert_eq!(started.fs.meta().owner(), dev);
    unmount(started);
}

/// MNT-01: with no `--root` the mount opens the default branch, also when
/// the head belongs to another branch.
#[test]
fn mounts_the_default_branch() {
    let (_dir, store, main) = seeded();
    let dev = clone_branch(&store, "dev");
    let out = root("set", &store, &["dev", "default"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(head(&store).owner, main);

    let started = start_on(&store, None);
    assert_eq!(started.fs.meta().owner(), dev);
    assert!(RootLock::is_held(&store, &dev));
    assert_eq!(head(&store).owner, dev, "the scan names the default branch");
    started.stop();
}

/// One mount per store: while `dev` is mounted, a mount of `main` is refused
/// with the store-in-use message.
#[test]
fn a_second_mount_of_another_ref_is_refused() {
    let (_dir, store, _main) = seeded();
    clone_branch(&store, "dev");
    let started = start_on(&store, Some("dev"));
    let err = start_error(&store, Some("main"));
    assert!(err.contains("is in use"), "{err}");
    assert!(store.join("mount.lock").exists(), "the mount.lock of the first mount stays");
    started.stop();
}

/// A selector that names no ref is refused with `cannot mount`, and nothing
/// is written: not for a missing name, not for an ID prefix that no ref has.
/// (A tag mounts read-only since 34-05, so it is no longer a refused case.)
#[test]
fn root_selector_errors_write_nothing() {
    let (_dir, store, _main) = seeded();
    clone_ref(&store, "main", "v1", Some("tag"));
    let listing = segment_listing(&store);
    for sel in ["nosuch", "ffffffffffff"] {
        let err = start_error(&store, Some(sel));
        assert!(err.starts_with("cannot mount "), "{sel}: {err}");
        assert!(err.contains(sel), "{sel}: {err}");
        assert_eq!(segment_listing(&store), listing, "{sel}: nothing was written");
        assert!(!store.join("mount.lock").exists(), "{sel}");
    }
}

// ── Tag and pin mounts (34-05): read-only, no switch, no log ─────────────────

/// MNT-01, SC1: a tag mounts read-only. Main moves after the tag was made, so
/// the mount shows the tag's tree, not the head. The mount has the `RO`
/// option and the handlers refuse a change with `EROFS`. The ref lock of the
/// tag is not held (no lock file), the head owner stays `main`, and after the
/// unmount the segments, the head and every target are as they were.
#[test]
fn a_tag_mounts_read_only() {
    let (_dir, store, main) = seeded();
    let v1 = clone_ref(&store, "main", "v1", Some("tag"));
    let v1_target = target_of(&store, &v1);

    // Main moves: its tree gets `new.txt`, the tag's tree does not have it.
    let started = start_on(&store, Some("main"));
    write_file(&started.fs, "new.txt", b"after the tag");
    unmount(started);
    let main_target = target_of(&store, &main);
    assert_ne!(main_target, v1_target);
    let listing = segment_listing(&store);
    let before = head(&store);
    assert_eq!(before.owner, main);

    let started = start_on(&store, Some("v1"));
    assert!(started.config.mount_options.contains(&fuser::MountOption::RO), "a tag mount has the RO option");
    assert!(started.fs.is_read_only());
    assert!(sees(&started.fs, "a.txt"));
    assert!(!sees(&started.fs, "new.txt"), "the tag's tree has no file of a later commit");
    assert_eq!(read_all(&started.fs, "a.txt").as_deref(), Some(&b"hello"[..]));
    assert!(matches!(handlers::handle_create(&started.fs, 1, "x.txt", 0o100_644, 0o022, 501, 20, libc::O_RDWR), handlers::CreateResult::Error(e) if e == libc::EROFS));
    assert!(matches!(handlers::handle_mkdir(&started.fs, 1, "d", 0o755, 0o022, 501, 20), handlers::EntryResult::Error(e) if e == libc::EROFS));
    assert!(!RootLock::is_held(&store, &v1), "no lock file, so no lock");
    assert!(!store.join("roots").join(format!("{v1}.lock")).exists(), "a read-only mount makes no lock file");
    let state = scan(&store);
    let h = state.head.as_ref().unwrap();
    assert_eq!((h.owner, h.commit), (before.owner, before.commit), "no switch: the head owner stays main");
    assert!(state.log.is_empty(), "no write log");
    assert_eq!(segment_listing(&store), listing, "the start and the refused changes wrote no segment");
    unmount(started);

    assert_eq!(segment_listing(&store), listing, "the unmount wrote no segment");
    let after = head(&store);
    assert_eq!((after.owner, after.commit), (before.owner, before.commit));
    assert_eq!(target_of(&store, &v1), v1_target, "the tag did not move");
    assert_eq!(target_of(&store, &main), main_target, "main did not move");
    assert!(!store.join("roots").join(format!("{v1}.lock")).exists());
    assert!(!store.join("mount.lock").exists(), "stop removed mount.lock");
}

/// MNT-02 rule of 33-10: a tag mount makes no lock file. When the file
/// `roots/<id>.lock` exists, the mount takes the lock shared while it runs, and
/// it does not remove the file.
#[test]
fn a_tag_mount_takes_an_existing_ref_lock_shared() {
    let (_dir, store, _main) = seeded();
    let v1 = clone_ref(&store, "main", "v1", Some("tag"));
    std::fs::create_dir_all(store.join("roots")).unwrap();
    let file = RootLock::path(&store, &v1);
    std::fs::write(&file, b"").unwrap();
    assert!(!RootLock::is_held(&store, &v1));

    let started = start_on(&store, Some("v1"));
    assert!(RootLock::is_held(&store, &v1), "the file exists, so the mount holds the lock");
    // Shared, not exclusive: a second shared lock is granted while the mount runs.
    let second = RootLock::try_acquire_existing(&store, &v1, true).unwrap();
    assert!(second.is_some(), "the mount holds the lock of the tag shared");
    drop(second);
    unmount(started);
    assert!(!RootLock::is_held(&store, &v1), "stop released the lock");
    assert!(file.exists(), "a read-only mount does not remove the file");
}

/// A pin mounts read-only and shows the tree of main at the time of the pin.
#[test]
fn a_pin_mounts_read_only() {
    let (_dir, store, main) = seeded();
    let out = slicefs(&["pin".as_ref(), "add".as_ref(), store.as_os_str(), "--ref".as_ref(), "main".as_ref(), "--name".as_ref(), "p".as_ref()]);
    assert!(out.status.success(), "pin add failed: {}", String::from_utf8_lossy(&out.stderr));
    let started = start_on(&store, Some("main"));
    write_file(&started.fs, "late.txt", b"after the pin");
    unmount(started);
    let main_target = target_of(&store, &main);
    let listing = segment_listing(&store);
    let before = head(&store);

    let started = start_on(&store, Some("p"));
    assert!(started.config.mount_options.contains(&fuser::MountOption::RO));
    assert!(started.fs.is_read_only());
    assert!(sees(&started.fs, "a.txt"));
    assert!(!sees(&started.fs, "late.txt"), "the pin shows main as it was at the pin time");
    assert!(matches!(handlers::handle_mkdir(&started.fs, 1, "d", 0o755, 0o022, 501, 20), handlers::EntryResult::Error(e) if e == libc::EROFS));
    unmount(started);

    assert_eq!(segment_listing(&store), listing, "nothing was written");
    let after = head(&store);
    assert_eq!((after.owner, after.commit), (before.owner, before.commit));
    assert_eq!(target_of(&store, &main), main_target);
}

/// OQ1: a crash on `main` leaves a write log. A tag mount replays it onto
/// `main` first and commits it (the target of `main` moves), then mounts the
/// tag read-only. The tag's tree does not show the replayed file, and the
/// head owner stays `main` (no switch).
#[test]
fn a_tag_mount_replays_a_crash_log_first() {
    let (_dir, store, main) = seeded();
    let v1 = clone_ref(&store, "main", "v1", Some("tag"));
    let v1_target = target_of(&store, &v1);
    let main_before = target_of(&store, &main);

    let started = start_on(&store, Some("main"));
    write_file(&started.fs, "m.txt", b"written before the crash");
    crash(started);
    assert!(!scan(&store).log.is_empty(), "the crash left a log");

    let started = start_on(&store, Some("v1"));
    assert!(started.fs.is_read_only());
    assert!(!sees(&started.fs, "m.txt"), "the tag's tree does not show the replayed file");
    assert!(sees(&started.fs, "a.txt"));
    let state = scan(&store);
    let h = state.head.as_ref().unwrap();
    assert_eq!(h.owner, main, "no switch: the head owner is the crashed ref");
    assert!(state.log.is_empty(), "the recovery closed the log");
    let main_after = state.registry.get(&main).unwrap().target;
    assert_ne!(main_after, main_before, "the replay commit moved main");
    assert_eq!(state.registry.get(&v1).unwrap().target, v1_target, "the tag did not move");
    unmount(started);

    assert_eq!(file_in(&store, &main_after, "m.txt").as_deref(), Some(&b"written before the crash"[..]), "main has the write");
    assert_eq!(file_in(&store, &v1_target, "m.txt"), None, "the tag has no write");
    assert_eq!(target_of(&store, &main), main_after, "the tag mount did not move main again");
}

// ── The WR-02 rescue (34-02): a head that no ref names ───────────────────────

/// `root create <store> --name <name>`: the ID of the new branch (a branch at
/// an empty commit, not at the commit of `main`).
fn create_named(store: &Path, name: &str) -> RefId {
    let out = root("create", store, &["--name", name]);
    assert!(out.status.success(), "root create failed: {}", String::from_utf8_lossy(&out.stderr));
    RefId::parse(String::from_utf8(out.stdout).unwrap().trim_end()).expect("a ref ID")
}

/// `root <sub> <store> <extra...>` that must succeed.
fn root_ok(sub: &str, store: &Path, extra: &[&str]) {
    let out = root(sub, store, extra);
    assert!(out.status.success(), "root {sub} {extra:?} failed: {}", String::from_utf8_lossy(&out.stderr));
}

/// The WR-02 state: `dev` is a new branch with its own empty commit and the
/// default branch, and `main` is deleted. The head has owner NIL, and its
/// commit `C` (the old tree with `a.txt`) is the target of no ref. Returns
/// `dev` and `C`.
fn detach_head(store: &Path) -> (RefId, ObjectKey) {
    let dev = create_named(store, "dev");
    root_ok("set", store, &["dev", "default"]);
    root_ok("delete", store, &["main"]);
    let h = head(store);
    assert_eq!(h.owner, RefId::NIL, "the head is detached");
    let state = scan(store);
    assert!(state.registry.iter().all(|e| e.target != h.commit), "no ref names the head commit");
    (dev, h.commit)
}

/// The refs of `store` of kind `kind`.
fn refs_of_kind(store: &Path, kind: metadata::registry::RefKind) -> Vec<metadata::registry::RefEntry> {
    scan(store).registry.iter().filter(|e| e.kind == kind).cloned().collect()
}

/// The clock in Unix seconds.
fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// WR-02, the rule of the rescue: a mount never switches away from a head that
/// no ref names, unless a ref holds that head first. The start of the default
/// branch keeps the old head `C` as one temporary branch with an end time of
/// 24 h; the scan right after the start (the switch is done, the mount runs)
/// shows the ref; `gc` does not free `C`.
#[test]
fn a_detached_head_is_kept_as_a_temp_branch() {
    let (_dir, store, _main) = seeded();
    let (dev, c) = detach_head(&store);

    let t0 = now_secs();
    let started = start_on(&store, None);
    let t1 = now_secs();
    assert_eq!(started.fs.meta().owner(), dev, "the mount switched to the default branch");

    // The invariant, checked on the state of the running mount.
    let state = scan(&store);
    assert_eq!(state.head.unwrap().owner, dev);
    let temps = refs_of_kind(&store, metadata::registry::RefKind::Temp);
    assert_eq!(temps.len(), 1, "exactly one temporary branch");
    let temp = &temps[0];
    assert_eq!(temp.target, c, "it keeps the old head");
    assert_eq!(temp.parent, Some(c));
    let expires: u64 = temp.props.get("expires").expect("an end time").parse().unwrap();
    assert!((t0 + 86_400..=t1 + 86_400).contains(&expires), "the end time is now + 24 h: {expires} not in [{t0}, {t1}] + 86400");
    assert!(state.registry.iter().any(|e| e.target == c), "a ref names C while the mount runs");
    unmount(started);

    assert_eq!(refs_of_kind(&store, metadata::registry::RefKind::Temp).len(), 1, "the unmount keeps it");
    assert!(state_names(&store, &c));
}

/// True when a ref of the committed state of `store` has the target `commit`.
fn state_names(store: &Path, commit: &ObjectKey) -> bool {
    scan(store).registry.iter().any(|e| e.target == *commit)
}

/// The state that was kept survives `gc`: its data is still readable after
/// the mount of the default branch and a garbage collection.
#[test]
fn a_detached_head_survives_gc() {
    let (_dir, store, _main) = seeded();
    let (_dev, c) = detach_head(&store);
    unmount(start_on(&store, None));

    let out = slicefs(&[std::ffi::OsStr::new("gc"), store.as_os_str()]);
    assert!(out.status.success(), "gc failed: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(file_in(&store, &c, "a.txt").as_deref(), Some(&b"hello"[..]), "the old head is not freed");
}

/// The note on stderr is the text of `rescue_note` (checked in a unit test);
/// here the binary-free part: the rescue makes its ref before the switch
/// record, so a crash right after the start still has the ref in the scan.
#[test]
fn the_rescue_ref_is_durable_after_a_crash() {
    let (_dir, store, _main) = seeded();
    let (dev, c) = detach_head(&store);

    let started = start_on(&store, None);
    write_file(&started.fs, "crash.txt", b"after the rescue");
    crash(started);

    let state = scan(&store);
    assert_eq!(state.head.unwrap().owner, dev);
    assert!(state.registry.iter().any(|e| e.target == c && e.kind == metadata::registry::RefKind::Temp), "the rescue ref survives the crash");
    let started = start_on(&store, None);
    assert!(sees(&started.fs, "crash.txt"));
    unmount(started);
    assert_eq!(refs_of_kind(&store, metadata::registry::RefKind::Temp).len(), 1, "the second start made no second rescue ref");
}

/// A store with no refs gets no rescue ref: its head is "named by no ref" too,
/// and a ref would make `check_default` refuse the next mount (Pitfall 5).
#[test]
fn no_rescue_on_a_store_with_no_refs() {
    let (_dir, store, _main) = seeded();
    root_ok("delete", &store, &["main", "--force"]);
    assert!(scan(&store).registry.is_empty());
    assert_eq!(head(&store).owner, RefId::NIL);

    unmount(start_on(&store, None));
    assert!(scan(&store).registry.is_empty(), "no rescue ref on a store with no refs");
    assert_eq!(head(&store).owner, RefId::NIL);

    unmount(start_on(&store, None));
    assert!(scan(&store).registry.is_empty());
}

/// A head that a ref names needs no rescue ref.
#[test]
fn no_rescue_when_a_ref_names_the_head() {
    let (_dir, store, _main) = seeded();
    let dev = clone_branch(&store, "dev");
    root_ok("set", &store, &["dev", "default"]);
    root_ok("delete", &store, &["main"]);
    let h = head(&store);
    assert_eq!(h.owner, RefId::NIL);
    assert_eq!(target_of(&store, &dev), h.commit, "dev names the head commit");

    let started = start_on(&store, None);
    assert_eq!(started.fs.meta().owner(), dev);
    assert!(refs_of_kind(&store, metadata::registry::RefKind::Temp).is_empty(), "no rescue ref");
    unmount(started);
    assert!(refs_of_kind(&store, metadata::registry::RefKind::Temp).is_empty());
}

/// A refused start makes no rescue ref: the rescue runs after the log guard.
#[test]
fn a_refused_start_makes_no_rescue_ref() {
    let (_dir, store, _main) = seeded();
    detach_head(&store);
    let listing = segment_listing(&store);
    let err = start_error(&store, Some("nosuch"));
    assert!(err.starts_with("cannot mount "), "{err}");
    assert_eq!(segment_listing(&store), listing, "nothing was written");
    assert!(refs_of_kind(&store, metadata::registry::RefKind::Temp).is_empty());
}

// ── `--root` with a temp ref or an ambiguous name (34-02 task 3) ─────────────

/// The number of the next segment of `store`.
fn next_segment(store: &Path) -> u64 {
    std::fs::read_dir(store.join("segments"))
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().to_string_lossy().to_string();
            n.strip_prefix("segment-")?.strip_suffix(".seg")?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

/// Plant a temp ref `name` at the head commit of `store` (parent the head
/// commit, an end time 24 h away), the way a mount does: through the library,
/// then commit and close, so that the next `start` finds a clean store.
fn plant_temp(store: &Path, name: &str) -> RefId {
    let commit = head(store).commit;
    let entry = metadata::registry::RefEntry {
        id: RefId::new_v7(1_700_000_000_000, [9; 10]),
        kind: metadata::registry::RefKind::Temp,
        target: commit,
        created_at: 1_700_000_000,
        parent: Some(commit),
        props: [("name".to_owned(), name.to_owned()), ("expires".to_owned(), (now_secs() + 86_400).to_string())].into_iter().collect(),
    };
    let id = entry.id;
    let io = Arc::new(Mutex::new(content::store_io(store).unwrap()));
    let mut meta = common::load_attached(store, io.clone());
    meta.set_wal(metadata::wal::create_wal(metadata::wal::WalConfig::PerOp, store, next_segment(store)).unwrap());
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    fs.meta().put_ref(entry).unwrap();
    fs.meta().commit().unwrap();
    fs.meta().shutdown_wal().unwrap();
    fs.content().close().unwrap();
    id
}

/// OQ2: `--root` of a temp ref is refused, by ID and by name, before any
/// write. The message names the ref and the command that promotes it.
#[test]
fn root_temp_is_refused_with_the_promote_hint() {
    let (_dir, store, _main) = seeded();
    let t = plant_temp(&store, "t");
    let listing = segment_listing(&store);
    for sel in [t.to_string(), "t".to_owned()] {
        let err = start_error(&store, Some(&sel));
        assert!(err.contains(&t.to_string()), "{sel}: the message names the ref: {err}");
        assert!(err.contains("temporary branch"), "{sel}: {err}");
        assert!(err.contains(&format!("slicefs root set {} {t} kind branch", store.display())), "{sel}: the promote command: {err}");
        assert_eq!(segment_listing(&store), listing, "{sel}: nothing was written");
        assert!(!store.join("mount.lock").exists(), "{sel}");
    }
    // After the promote the same selector mounts.
    root_ok("set", &store, &[&t.to_string(), "kind", "branch"]);
    let started = start_on(&store, Some("t"));
    assert_eq!(started.fs.meta().owner(), t);
    unmount(started);
}

/// A name that two refs share is ambiguous: the mount is refused, the message
/// names both IDs, and nothing is written.
#[test]
fn an_ambiguous_root_is_refused() {
    let (_dir, store, _main) = seeded();
    let a = clone_branch(&store, "x");
    let b = clone_branch(&store, "x");
    let listing = segment_listing(&store);
    let err = start_error(&store, Some("x"));
    assert!(err.starts_with("cannot mount x"), "{err}");
    assert!(err.contains(&a.to_string()) && err.contains(&b.to_string()), "both candidates are named: {err}");
    assert_eq!(segment_listing(&store), listing, "nothing was written");
    assert!(!store.join("mount.lock").exists());
}
