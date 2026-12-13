//! `slicefs seed` into a store with data (OBJ-04, R-1 of Phase 49): the seed
//! writes a new root. A lean writer puts the tree and publishes one tag with a
//! snapshot object; no branch is made, and the old roots stay readable.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use metadata::names::{RefInfo, RefKind};
use metadata::store::DictMetadataStore;
use metadata::store_io::StoreIo;
use slicefs_cli::seed;
use slicefs_traits::metadata::MetadataStore;
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(300);

/// A source directory `dir/<name>` with `files` (path relative to the root,
/// content). Directories on the way are made.
fn source(dir: &Path, name: &str, files: &[(&str, Vec<u8>)]) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(&root).unwrap();
    for (path, data) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
    root
}

/// The files of the tree A.
fn tree_a() -> Vec<(&'static str, Vec<u8>)> {
    vec![("a.txt", b"the first tree".to_vec()), ("sub/big.bin", (0..200_000u32).map(|n| (n % 251) as u8).collect())]
}

/// The files of the tree B (another content).
fn tree_b() -> Vec<(&'static str, Vec<u8>)> {
    vec![("b.txt", b"the second tree".to_vec()), ("deep/er/c.bin", (0..90_000u32).map(|n| (n % 241) as u8).collect())]
}

/// The refs of the store.
fn refs(app: &slicefs::App, store: &Path) -> Vec<RefInfo> {
    slicefs_cli::open::ref_map(app, store).unwrap().list_all().unwrap()
}

fn of_kind(all: &[RefInfo], kind: RefKind) -> Vec<RefInfo> {
    all.iter().filter(|r| r.kind == kind).cloned().collect()
}

/// The content of the file at `path` (relative) in the tree of `io` at `commit`.
fn read_file(io: StoreIo, commit: &storage_engine::Commit, path: &str) -> Vec<u8> {
    let cs = Arc::clone(io.store());
    let head = metadata::commit::read_head(&cs, commit).expect("the head commit reads");
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(io)), &head.root).expect("the tree loads");
    let mut ino = 1;
    for part in path.split('/') {
        ino = meta.lookup(ino, part).unwrap_or_else(|e| panic!("{path}: {part}: {e}"));
    }
    let manifest = meta.get_manifest(ino).unwrap();
    slicefs_cli::content::get_all(&cs, &manifest[0]).expect("the content reads")
}

/// Every file of `files` reads back through the tag `tag`.
fn assert_tag_has(app: &slicefs::App, store: &Path, tag: &str, files: &[(&str, Vec<u8>)]) {
    for (path, data) in files {
        let (io, commit) = slicefs_cli::open::store_io_read_tag(app, store, tag, false).unwrap();
        assert!(read_file(io, &commit, path) == *data, "{path} through the tag {tag}");
    }
}

/// Every file of `files` reads back through the branch of this host.
fn assert_branch_has(app: &slicefs::App, store: &Path, files: &[(&str, Vec<u8>)]) {
    for (path, data) in files {
        let (io, commit) = slicefs_cli::open::store_io_read_branch(app, store, &common::branch()).unwrap();
        assert!(read_file(io, &commit.unwrap(), path) == *data, "{path} through the branch");
    }
}

#[test]
fn a_seed_into_a_store_with_data_makes_a_new_tag() {
    let _dog = common::watchdog("a_seed_into_a_store_with_data_makes_a_new_tag", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    let before = refs(&app, &store);
    assert_eq!(of_kind(&before, RefKind::Branch).len(), 1, "the first seed makes the branch of this host");
    assert!(of_kind(&before, RefKind::Tag).is_empty());

    seed::run_seed(&app, &store, &source(dir.path(), "b", &tree_b()), None).expect("a seed into a store with data works");

    let after = refs(&app, &store);
    let branches = of_kind(&after, RefKind::Branch);
    assert_eq!(branches.len(), 1, "no new branch");
    assert_eq!(branches[0].id, of_kind(&before, RefKind::Branch)[0].id);
    let tags = of_kind(&after, RefKind::Tag);
    assert_eq!(tags.len(), 1, "one new tag");
    let tag = &tags[0];
    assert_eq!(tag.engine_name, tag.id.to_string(), "a tag with no name is named by the text of its ID");
    assert_eq!(tag.props.parent, None, "a new root has no parent");
    assert_eq!(tag.props.name, None);

    let es = chunk_store::engine::dir_store(&store).unwrap();
    assert!(es.tag(&tag.engine_name).unwrap().snap.is_some(), "the commit of the tag has a snapshot object");

    assert_tag_has(&app, &store, &tag.engine_name, &tree_b());
    assert_branch_has(&app, &store, &tree_a());
}

#[test]
fn a_store_with_only_tags_is_a_store_with_data() {
    let _dog = common::watchdog("a_store_with_only_tags_is_a_store_with_data", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let opts = seed::SeedOptions { name: Some("first".into()), ..seed::SeedOptions::default() };
    seed::run_seed_opts(&app, &store, &source(dir.path(), "a", &tree_a()), &opts).unwrap();
    let all = refs(&app, &store);
    assert!(of_kind(&all, RefKind::Branch).is_empty(), "--name into a new store makes no branch");
    assert_eq!(of_kind(&all, RefKind::Tag).len(), 1);

    seed::run_seed(&app, &store, &source(dir.path(), "b", &tree_b()), None).unwrap();
    let all = refs(&app, &store);
    assert!(of_kind(&all, RefKind::Branch).is_empty(), "a store whose refs are tags has data: no branch of this host");
    let tags = of_kind(&all, RefKind::Tag);
    assert_eq!(tags.len(), 2, "a second tag");
    let second = tags.iter().find(|t| t.engine_name != "first").unwrap();
    assert_tag_has(&app, &store, "first", &tree_a());
    assert_tag_has(&app, &store, &second.engine_name, &tree_b());
}

#[test]
fn a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host() {
    let _dog = common::watchdog("a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    slicefs_cli::header::create(&app, &store).unwrap();
    seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    let all = refs(&app, &store);
    assert_eq!(of_kind(&all, RefKind::Branch).len(), 1, "a seed that a crash stopped goes on as a new store");
    assert!(of_kind(&all, RefKind::Tag).is_empty());
    assert_branch_has(&app, &store, &tree_a());
}

/// The tag named `name`, if there is one.
fn tag_named(app: &slicefs::App, store: &Path, name: &str) -> Option<RefInfo> {
    of_kind(&refs(app, store), RefKind::Tag).into_iter().find(|t| t.engine_name == name)
}

/// D-6: `--name` names the new tag. The same directory again is a success
/// that gives the existing tag; another tree is `NameTaken`, and no tag is
/// made.
#[test]
fn seed_with_a_name_follows_the_name_rule() {
    let _dog = common::watchdog("seed_with_a_name_follows_the_name_rule", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    let b = source(dir.path(), "b", &tree_b());
    let named = seed::SeedOptions { name: Some("rel".into()), ..seed::SeedOptions::default() };

    seed::run_seed_opts(&app, &store, &b, &named).unwrap();
    let first = tag_named(&app, &store, "rel").expect("the tag rel");
    assert_eq!(first.props.name.as_deref(), Some("rel"));
    assert_tag_has(&app, &store, "rel", &tree_b());

    // The same directory again: the tag of the same tree exists, so this is a
    // success, and nothing is made.
    seed::run_seed_opts(&app, &store, &b, &named).expect("the same tree under a taken name is a success");
    let tags = of_kind(&refs(&app, &store), RefKind::Tag);
    assert_eq!(tags.len(), 1, "no new tag");
    assert_eq!(tags[0].id, first.id, "the tag is the one that was there");

    // Another tree under the same name: NameTaken, and no new tag.
    let c = source(dir.path(), "c", &[("other.txt", b"another tree".to_vec())]);
    let err = seed::run_seed_opts(&app, &store, &c, &named).unwrap_err().to_string();
    assert_eq!(err, metadata::names::RefError::NameTaken("rel".into()).to_string());
    let tags = of_kind(&refs(&app, &store), RefKind::Tag);
    assert_eq!(tags.len(), 1, "a refused name makes no tag");
    assert_eq!(tags[0].id, first.id);
    assert_tag_has(&app, &store, "rel", &tree_b());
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

/// Small files (below the minimum chunk of 4 KiB) of random content.
fn small_files() -> Vec<(String, Vec<u8>)> {
    (0..64u64)
        .map(|n| {
            let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let data = (0..3000)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            (format!("d{}/f{n}.bin", n % 4), data)
        })
        .collect()
}

/// R-4: `--dedup-from` gives the lean writer the snapshot objects of its
/// refs, so the small objects that a base has are not stored again. A ref
/// whose commit has no snapshot object is refused before anything is written.
#[test]
fn dedup_from_finds_the_small_objects_of_a_base() {
    let _dog = common::watchdog("dedup_from_finds_the_small_objects_of_a_base", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let store = dir.path().join("store");
    let files = small_files();
    let files: Vec<(&str, Vec<u8>)> = files.iter().map(|(p, d)| (p.as_str(), d.clone())).collect();
    let src = source(dir.path(), "a", &files);
    let named = |n: &str| seed::SeedOptions { name: Some(n.into()), ..seed::SeedOptions::default() };
    seed::run_seed_opts(&app, &store, &src, &named("t1")).unwrap();
    seed::run_seed_opts(&app, &store, &source(dir.path(), "b", &tree_b()), &named("t2")).unwrap();

    // With the bases t2 and t1 (newest first): the files of t1 are found.
    let start = pack_bytes(&store);
    let with = seed::SeedOptions { dedup_from: vec!["t2".into(), "t1".into()], ..seed::SeedOptions::default() };
    seed::run_seed_opts(&app, &store, &src, &with).unwrap();
    let deduped = pack_bytes(&store) - start;

    // With no base the same files are stored again.
    let start = pack_bytes(&store);
    seed::run_seed(&app, &store, &src, None).unwrap();
    let again = pack_bytes(&store) - start;
    let raw: u64 = files.iter().map(|(_, d)| d.len() as u64).sum();
    assert!(again >= raw, "with no base every file is stored again: {again} of {raw} bytes");
    assert!(deduped * 4 < again, "with the bases the small files are not stored again: {deduped} bytes, {again} with no base");

    // Every new tag reads back.
    for t in of_kind(&refs(&app, &store), RefKind::Tag) {
        if t.engine_name != "t2" {
            assert_tag_has(&app, &store, &t.engine_name, &files);
        }
    }

    // A branch whose head has no snapshot object (a commit of `root create`)
    // is refused before anything is written; so is a ref that is not there.
    slicefs_cli::roots::create(&app, &store, Some("plain"), false).unwrap();
    let before = (pack_bytes(&store), refs(&app, &store).len());
    for (base, want) in [("plain", "has no snapshot object"), ("missing", "--dedup-from missing")] {
        let opts = seed::SeedOptions { dedup_from: vec![base.into()], ..seed::SeedOptions::default() };
        let err = seed::run_seed_opts(&app, &store, &src, &opts).unwrap_err().to_string();
        assert!(err.contains(want) && err.contains(&format!("--dedup-from {base}")), "{err}");
        assert_eq!((pack_bytes(&store), refs(&app, &store).len()), before, "a refused base writes nothing");
    }

    // A new store has no refs: a base is refused, and no store is made.
    let fresh = dir.path().join("fresh");
    let opts = seed::SeedOptions { dedup_from: vec!["t1".into()], ..seed::SeedOptions::default() };
    let err = seed::run_seed_opts(&app, &fresh, &src, &opts).unwrap_err().to_string();
    assert!(err.contains("--dedup-from t1") && err.contains("has no refs"), "{err}");
    assert!(!fresh.join("pack").exists(), "a refused base writes no pack");
}

// ── R-2: a long seed keeps its packs ─────────────────────────────────────────

/// The virtual time of the clock between two files of a long seed.
const STEP: Duration = Duration::from_secs(2 * 60);

/// The files of a long seed: 20 files of 2 minutes each are 40 virtual
/// minutes, longer than the default `expire` (15 minutes).
const LONG_FILES: u64 = 20;

/// The `Tuning` of a long seed: the default `expire` (15 minutes), a `renew`
/// of 3 minutes and a `poll` of 1 minute (fewer durable lease writes than the
/// default), and small packs, so the seed seals packs before its end.
fn long_tuning() -> storage_engine::Tuning {
    storage_engine::Tuning {
        renew: Duration::from_secs(3 * 60),
        poll: Duration::from_secs(60),
        pack_bytes: 128 << 10,
        max_object: 64 << 10,
        ..storage_engine::Tuning::default()
    }
}

/// The files of a long seed: 40 KiB of random content each, so each file
/// fills a third of a pack.
fn long_files() -> Vec<(String, Vec<u8>)> {
    (0..LONG_FILES)
        .map(|n| {
            let mut x = (n + 1).wrapping_mul(0xD1B5_4A32_D192_ED03);
            let data = (0..40 << 10)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    x as u8
                })
                .collect();
            (format!("f{n:02}.bin"), data)
        })
        .collect()
}

/// What a long seed did.
struct Long {
    /// The result of the seed.
    seeded: Result<(), String>,
    /// The store, its source files, and the app of the seed.
    store: PathBuf,
    files: Vec<(String, Vec<u8>)>,
    app: slicefs::App,
    /// The virtual time that the seed used.
    used: Duration,
    /// The reports of the collector rounds.
    reports: Vec<String>,
    _dir: TempDir,
}

/// A seed of [`long_files`] on a `ManualClock`. A hook after each file moves
/// the clock by [`STEP`] (the renew thread renews on its way) and runs one
/// collector round of a second app on the same store and clock. `existing`:
/// the store has data first (the seed makes a new tag), else the seed is the
/// first one (the branch of this host). `renew`: false turns the renew thread
/// off, to show the loss.
fn long_seed(existing: bool, renew: bool) -> Long {
    let dir = TempDir::new().unwrap();
    let clock = storage_engine::ManualClock::new();
    let app = common::manual_app(Arc::clone(&clock), long_tuning());
    let gc_app = Arc::new(common::manual_app(Arc::clone(&clock), long_tuning()));
    let store = dir.path().join("store");
    if existing {
        seed::run_seed(&app, &store, &source(dir.path(), "a", &tree_a()), None).unwrap();
    }
    let files = long_files();
    let as_ref: Vec<(&str, Vec<u8>)> = files.iter().map(|(p, d)| (p.as_str(), d.clone())).collect();
    let src = source(dir.path(), "long", &as_ref);

    let reports = Arc::new(Mutex::new(Vec::new()));
    let hook = {
        let (clock, gc_app, store, reports) = (Arc::clone(&clock), Arc::clone(&gc_app), store.clone(), Arc::clone(&reports));
        move || {
            clock.advance(STEP);
            let t = long_tuning();
            // A round can wait for the writer lease up to `expire`; the drive
            // moves the clock while it waits.
            let report = clock.drive(t.poll, t.expire + 4 * t.poll, || slicefs_cli::gc::gc_report(&*gc_app, &store, &slicefs_cli::gc::GcOptions::default()));
            reports.lock().unwrap().push(report.unwrap_or_else(|e| format!("gc failed: {e}")));
        }
    };
    let opts = seed::SeedOptions { hooks: seed::SeedHooks { after_file: Some(Arc::new(hook)), no_renew: !renew, ..seed::SeedHooks::default() }, ..seed::SeedOptions::default() };
    let start = storage_engine::Clock::now(&*clock);
    let seeded = seed::run_seed_opts(&app, &store, &src, &opts).map(drop).map_err(|e| e.to_string());
    let used = storage_engine::Clock::now(&*clock) - start;
    let reports = std::mem::take(&mut *reports.lock().unwrap());
    Long { seeded, store, files, app, used, reports, _dir: dir }
}

/// The packs that the `gc:` lines of a round report freed.
fn freed_packs(report: &str) -> u64 {
    report
        .lines()
        .filter_map(|l| l.strip_prefix("gc: freed "))
        .map(|l| l.split(' ').next().unwrap().parse::<u64>().unwrap())
        .sum()
}

/// The bytes of the packs that a round saw at its start.
fn before_bytes(report: &str) -> u64 {
    let line = report.lines().find_map(|l| l.strip_prefix("store disk usage: before ")).expect("a disk usage line");
    line.split(' ').next().unwrap().parse().unwrap()
}

/// The checks of a long seed with the renew thread: it worked, it took longer
/// than the lease, the rounds ran, and every file reads back through the new
/// root.
fn assert_long_seed_kept(long: &Long, existing: bool) {
    assert_eq!(long.seeded, Ok(()), "rounds: {:#?}", long.reports);
    assert!(long.used >= STEP * LONG_FILES as u32, "the seed used {:?} of virtual time", long.used);
    assert!(long.used > storage_engine::Tuning::default().expire, "longer than the lease");
    assert_eq!(long.reports.len(), LONG_FILES as usize, "one round after each file");
    assert!(long.reports.iter().all(|r| !r.starts_with("gc failed")), "{:#?}", long.reports);
    assert!(long.reports.iter().all(|r| freed_packs(r) == 0), "no round freed a pack of the seed: {:#?}", long.reports);
    let written: u64 = long.files.iter().map(|(_, d)| d.len() as u64).sum();
    assert!(
        long.reports.iter().map(|r| before_bytes(r)).max().unwrap() > written / 2,
        "the rounds saw the sealed packs of the seed: {:#?}",
        long.reports
    );
    let files: Vec<(&str, Vec<u8>)> = long.files.iter().map(|(p, d)| (p.as_str(), d.clone())).collect();
    let all = refs(&long.app, &long.store);
    if existing {
        let tags = of_kind(&all, RefKind::Tag);
        assert_eq!(tags.len(), 1, "one new tag");
        assert_tag_has(&long.app, &long.store, &tags[0].engine_name, &files);
        assert_branch_has(&long.app, &long.store, &tree_a());
    } else {
        assert_eq!(of_kind(&all, RefKind::Branch).len(), 1);
        assert_branch_has(&long.app, &long.store, &files);
    }
}

#[test]
fn a_long_seed_into_a_store_with_data_keeps_its_packs() {
    let _dog = common::watchdog("a_long_seed_into_a_store_with_data_keeps_its_packs", LIMIT);
    assert_long_seed_kept(&long_seed(true, true), true);
}

#[test]
fn a_long_first_seed_keeps_its_packs() {
    let _dog = common::watchdog("a_long_first_seed_keeps_its_packs", LIMIT);
    assert_long_seed_kept(&long_seed(false, true), false);
}

/// The control: the same long seed with no renew thread loses its lease. A
/// collector round ends the lease after `expire`, and the seed ends with the
/// lost-lease text and publishes nothing.
#[test]
fn a_long_seed_with_no_renew_thread_loses_its_lease() {
    let _dog = common::watchdog("a_long_seed_with_no_renew_thread_loses_its_lease", LIMIT);
    let long = long_seed(true, false);
    let err = long.seeded.clone().expect_err("with no renew the seed must fail");
    assert!(err.starts_with("the lease of the seed of the tag ") && err.contains(" is lost: a collector may have freed its data"), "{err}");
    assert!(long.reports.iter().map(|r| freed_packs(r)).sum::<u64>() > 0, "a round freed a pack of the seed: {:#?}", long.reports);
    let all = refs(&long.app, &long.store);
    assert!(of_kind(&all, RefKind::Tag).is_empty(), "a seed that lost its lease publishes no tag");
    assert!(long.reports.iter().any(|r| r.contains("expired 1;")), "a round ended the lease: {:#?}", long.reports);
}
