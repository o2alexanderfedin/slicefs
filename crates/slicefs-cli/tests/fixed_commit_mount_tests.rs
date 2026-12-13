//! A mount of one fixed commit (a tag or a pin), OBJ-05 (plan 49-09).
//!
//! - R-7: the file system of such a mount gives the kernel a long entry and
//!   attribute TTL (`FIXED_TTL`), opens files with `FOPEN_KEEP_CACHE` and
//!   directories with `FOPEN_CACHE_DIR`. A branch mount and a following mount
//!   keep today's TTL and flags.
//! - D-7 (49-OWNER-DECISIONS): on S3 the open of the mount makes exactly one
//!   GET of the snapshot object and no GET of a pack table. The other requests
//!   (header, tag record, hold lease) are counted and printed on their own.
//!   This test runs on the S3 stub of `storage-s3` (feature `s3`).
//! - R-8 and CORR-02: on a store that this release can write, the mount takes
//!   no store lock and writes one record, its hold lease in `lease/`. The
//!   collector respects the hold, also after the tag is deleted. On a store
//!   with an unknown `ro_compat` flag, `--root` stays refused and the
//!   read-only branch mount keeps the shared store lock and a hold.
//!
//! The store lock is not the server lock of `ctl/`: that one is host-local
//! (the folder of the store on this machine), and every mount of a store that
//! this release can write takes it, also a mount of a tag. So two mounts of
//! one store on one host stay refused (`mount_roots_tests`).
//!
//! The mounts run in the test process through `slicefs_cli::mount::start`
//! and `Started::stop`: nothing is mounted on the host.

mod common;

#[cfg(feature = "s3")]
#[path = "../../storage-s3/tests/common/stub.rs"]
#[allow(dead_code, reason = "these tests use a part of the stub")]
mod stub_server;

use std::collections::BTreeMap;
#[cfg(feature = "s3")]
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use fuser::FopenFlags;
use metadata::names::RefKind;
use slicefs_cli::filesystem::{SliceFsFilesystem, FIXED_TTL};
use slicefs_cli::handlers;
use slicefs_cli::mount::{start, StartArgs, Started};
use slicefs_cli::{header, roots, seed};
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

/// The TTL of every mount that is not a mount of one fixed commit.
const SHORT_TTL: Duration = Duration::from_secs(1);

/// A random-looking file: the same bytes for the same `seed`.
fn pseudo_random(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// The source tree of every test: `a.txt` (5 bytes) and `big.bin` (300 KB
/// of bytes that no other file has).
fn source(dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    std::fs::write(src.join("big.bin"), pseudo_random(300_000, 7)).unwrap();
    src
}

/// A seeded directory store with a tag `v1` of the head of the host branch,
/// made by `app`.
fn tagged(app: &slicefs::App) -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    seed::run_seed(app, &store, &src, None).unwrap();
    roots::clone(app, &store, &common::branch(), Some("v1"), RefKind::Tag, false).unwrap();
    (dir, store)
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    common::watchdog(name, limit)
}

/// The names of the root directory of the mount.
fn listing(fs: &SliceFsFilesystem) -> Vec<String> {
    match handlers::handle_readdir(fs, 1, 0) {
        handlers::ReaddirResult::Ok(entries) => {
            let mut names: Vec<String> = entries.into_iter().map(|(_, _, n)| n).filter(|n| n != "." && n != "..").collect();
            names.sort();
            names
        }
        handlers::ReaddirResult::Error(e) => panic!("readdir of the root: errno {e}"),
    }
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

/// A clean unmount: `shutdown`, then stop.
fn unmount(started: Started) {
    assert!(started.fs.shutdown(), "the shutdown must work");
    started.stop();
}

/// Every file of the store directory `store` (relative names, with their
/// length), except the host-local folders of this machine: `local/` (the
/// journals of the tests' `App`) and `ctl/` (the server lock and the mount
/// lock of `ctl::prepare`). They are not records of the store.
fn records(store: &Path) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    let mut todo = vec![store.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            let rel = p.strip_prefix(store).unwrap().display().to_string();
            if rel == "local" || rel == "ctl" {
                continue;
            }
            let m = std::fs::symlink_metadata(&p).unwrap();
            if m.is_dir() {
                todo.push(p);
            } else {
                out.insert(rel, m.len());
            }
        }
    }
    out
}

// ── R-7: the TTL and the open flags ──────────────────────────────────────────

/// R-7, T-49-19: a mount of a tag and a mount of a pin give the kernel
/// `FIXED_TTL` and the cache flags. A writable branch mount and a read-only
/// branch mount (following or not) keep the TTL of 1 s (or the follow
/// interval) and today's flags.
#[test]
fn a_fixed_mount_has_the_long_ttl() {
    let app = common::app(None);
    let (_dir, store) = tagged(&app);
    let head = roots_head(&app, &store);
    let out = slicefs(&["pin".as_ref(), "add".as_ref(), store.as_os_str(), head.as_ref(), "--name".as_ref(), "p".as_ref()]);
    assert!(out.status.success(), "pin add failed: {}", String::from_utf8_lossy(&out.stderr));
    let keep = FopenFlags::FOPEN_KEEP_CACHE;
    let dir_flags = FopenFlags::FOPEN_KEEP_CACHE | FopenFlags::FOPEN_CACHE_DIR;

    for root in ["v1", "p"] {
        let started = start(&app, &store, &StartArgs { root: Some(root.into()), ..StartArgs::default() }, None).unwrap();
        let fs = &started.fs;
        assert!(fs.is_fixed(), "{root}: a mount of one fixed commit");
        assert_eq!(fs.ttl(), FIXED_TTL, "{root}: the long TTL");
        assert_eq!(FIXED_TTL, Duration::from_secs(365 * 24 * 60 * 60));
        assert_eq!(fs.open_flags(), keep, "{root}: files keep their pages");
        assert_eq!(fs.opendir_flags(), dir_flags, "{root}: directories keep their listing");
        unmount(started);
    }

    // The writable branch of this host.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(!started.fs.is_fixed());
    assert_eq!(started.fs.ttl(), SHORT_TTL, "a branch mount keeps the TTL of 1 s");
    assert_eq!(started.fs.open_flags(), FopenFlags::empty());
    assert_eq!(started.fs.opendir_flags(), FopenFlags::empty());
    unmount(started);

    // A read-only mount of the branch that does not poll (interval 0): its
    // view does not move, but the mount is not of a fixed commit.
    let args = StartArgs { read_only: true, follow_interval_secs: Some(0), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    assert!(!started.fs.is_fixed());
    assert_eq!(started.fs.ttl(), SHORT_TTL);
    assert_eq!(started.fs.open_flags(), FopenFlags::empty());
    assert_eq!(started.fs.opendir_flags(), FopenFlags::empty());
    started.stop();

    // A following mount: at most its interval, and direct I/O.
    let args = StartArgs { read_only: true, follow_interval_secs: Some(60), ..StartArgs::default() };
    let started = start(&app, &store, &args, None).unwrap();
    assert!(!started.fs.is_fixed());
    assert_eq!(started.fs.ttl(), SHORT_TTL, "a following mount keeps the short TTL");
    assert_eq!(started.fs.open_flags(), FopenFlags::FOPEN_DIRECT_IO);
    assert_eq!(started.fs.opendir_flags(), FopenFlags::empty());
    started.stop();
}

/// The commit hash of the head of the host branch.
fn roots_head(app: &slicefs::App, store: &Path) -> String {
    let info = slicefs_cli::open::ref_map(app, store).unwrap().resolve(&common::branch(), |_| true).unwrap();
    info.commit_key().to_hex()
}

/// `slicefs <args>`.
fn slicefs(args: &[&std::ffi::OsStr]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_slicefs")).args(args).output().expect("run slicefs")
}

// ── D-7: one GET of the snapshot object on S3 ────────────────────────────────

#[cfg(feature = "s3")]
mod s3 {
    use super::*;
    use slicefs::{Backend, Location, Parts};
    use storage_s3::{Login, S3Config, S3Store};
    use stub_server::Stub;

    /// The backend of `s3://` stores on the stub, with keys (the backend of
    /// `main` uses the login chain of AWS, which is process-wide).
    struct StubBackend {
        url: String,
    }

    impl Backend for StubBackend {
        fn scheme(&self) -> &str {
            "s3"
        }

        fn home_key(&self, at: &Location) -> Vec<u8> {
            match at {
                Location::Dir(dir) => slicefs::location::dir_key(dir),
                Location::Url { bucket, prefix, .. } => slicefs::location::url_key("s3", &[&self.url, bucket, prefix]),
            }
        }

        fn connect(&self, at: &Location, home: &Path) -> std::io::Result<Parts> {
            let Location::Url { bucket, prefix, .. } = at else {
                return Err(std::io::Error::other("not an S3 store"));
            };
            std::fs::create_dir_all(home)?;
            let config = S3Config {
                endpoint: Some(self.url.clone()),
                region: Some("us-east-1".to_string()),
                bucket: bucket.clone(),
                prefix: prefix.clone(),
                login: Login::Keys { access_key: "ACCESSKEYTEXT".to_string(), secret_key: "SECRETKEYTEXT".to_string() },
                path_style: true,
                allow_http: true,
                ca_file: None,
                page: 1000,
            };
            let s3 = Arc::new(S3Store::connect(config).map_err(|e| std::io::Error::other(e.to_string()))?);
            Ok(Parts { packs: s3.clone(), values: s3, scratch: home.join("scratch") })
        }
    }

    /// The classes of the stub, with the reads of the store header in the
    /// class `header`: its tag `sys/format` and the GETs in `header_packs`
    /// (the pack that holds the header object, and the pack-list object of
    /// the header commit, D-10).
    fn counts(seen: &[(&'static str, String)], header_packs: &BTreeSet<String>) -> BTreeMap<&'static str, usize> {
        let mut out: BTreeMap<&'static str, usize> =
            ["header", "value", "lease", "snap_get", "pack_table_get", "pack_data_get", "other"].iter().map(|c| (*c, 0)).collect();
        for (class, what) in seen {
            let class = if header_packs.contains(what) { "header" } else { class };
            *out.entry(class).or_default() += 1;
        }
        out
    }

    /// One counter line: `class=count` for each class.
    fn line(counts: &BTreeMap<&'static str, usize>) -> String {
        counts.iter().map(|(c, n)| format!("{c}={n}")).collect::<Vec<_>>().join(" ")
    }

    /// D-7: a tag mount on S3 opens with exactly one GET of its snapshot
    /// object and no GET of a pack table of its commit. The test runs the real
    /// open path (`mount::start` with `--root v1`, no kernel session), then
    /// reads the root listing and the files. The header (its tag and the GETs
    /// of the pack of the header object), value (tag record) and lease
    /// requests are counted and printed on their own.
    #[test]
    fn a_tag_mount_opens_with_one_snapshot_get() {
        let _dog = watchdog("a_tag_mount_opens_with_one_snapshot_get", Duration::from_secs(300));
        let stub = Stub::start();
        let dir = TempDir::new().unwrap();
        let local = dir.path().join("local");
        let config = slicefs::Config::builder().local_dir(&local).build().unwrap();
        let app = common::builder(config).backend(Arc::new(StubBackend { url: stub.url.clone() })).build().unwrap();
        let store = PathBuf::from("s3://fixed/store");
        let src = source(dir.path());
        seed::run_seed(&app, &store, &src, None).unwrap();
        roots::clone(&app, &store, &common::branch(), Some("v1"), RefKind::Tag, false).unwrap();
        let _ = stub.seen_with_class();

        // One read of the store header alone: its pack GETs are the reads of
        // the header object, and its snap GET is the read of the pack-list
        // object of the header commit (D-10: the record names no pack).
        header::check(&app, &store, header::Want::Read).unwrap();
        let one = stub.seen_with_class();
        let of_header = |c: &str| c.starts_with("pack_") || c == "snap_get";
        let header_packs: BTreeSet<String> = one.iter().filter(|(c, _)| of_header(c)).map(|(_, w)| w.clone()).collect();
        let tags = one.iter().filter(|(c, _)| *c == "header").count();
        let header_packs_per_read = one.iter().filter(|(c, _)| of_header(c)).count();
        assert_eq!(one.iter().filter(|(c, _)| *c == "snap_get").count(), 1, "a header read GETs the list object of the header commit once: {one:?}");
        eprintln!("requests of one header read: {}", line(&counts(&one, &BTreeSet::new())));
        assert!(!header_packs.is_empty() && tags > 0, "a header read GETs its tag and its pack: {one:?}");

        let started = start(&app, &store, &StartArgs { root: Some("v1".into()), ..StartArgs::default() }, None).unwrap();
        let open_seen = stub.seen_with_class();
        assert!(started.fs.is_fixed());
        assert_eq!(listing(&started.fs), vec!["a.txt".to_string(), "big.bin".to_string()]);
        assert_eq!(read_all(&started.fs, "a.txt").as_deref(), Some(&b"hello"[..]));
        assert_eq!(read_all(&started.fs, "big.bin").as_deref(), Some(&pseudo_random(300_000, 7)[..]));
        let reads_seen = stub.seen_with_class();
        unmount(started);

        let open = counts(&open_seen, &header_packs);
        let reads = counts(&reads_seen, &header_packs);
        let header_reads = open_seen.iter().filter(|(c, _)| *c == "header").count() / tags;
        eprintln!("requests of the open of the mount: {} (header reads: {header_reads})", line(&open));
        eprintln!("requests of the listing and the reads: {}", line(&reads));
        // Each GET of the header pack or of the list object of the header
        // commit in the open belongs to a header read: so no read of the
        // commit hides in the class `header`.
        let header_pack_gets = open_seen.iter().filter(|(_, w)| header_packs.contains(w)).count();
        assert_eq!(header_pack_gets, header_reads * header_packs_per_read, "the GETs of the header pack are header reads only: {open_seen:?}");
        assert_eq!(open["snap_get"], 1, "the open makes one GET of the snapshot object: {open:?}");
        assert_eq!(open["pack_table_get"], 0, "the open reads no pack table of the commit: {open_seen:?}");
        assert_eq!(reads["snap_get"], 0, "the listing and the reads use the copy of the open: {reads:?}");
        assert_eq!(reads["pack_table_get"], 0, "the reads find the packs in the snapshot object: {reads:?}");
        assert_eq!(reads["header"], 0, "the reads do not read the header: {reads:?}");
    }
}

// ── R-8 and CORR-02: no store lock, one hold lease ───────────────────────────

const RENEW: Duration = Duration::from_millis(100);
const POLL: Duration = Duration::from_millis(50);
const EXPIRE: Duration = Duration::from_secs(1);

/// An `App` with short lease times on `clock`.
fn manual_app(clock: &Arc<ManualClock>) -> slicefs::App {
    common::builder(slicefs::Config::default())
        .tuning(common::short_lease(RENEW, POLL, EXPIRE))
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .build()
        .unwrap()
}

/// R-8: a tag mount on a store that this release can write takes no store
/// lock: the exclusive store lock is free, a reader can take the shared one,
/// and `slicefs gc` runs while the mount runs. The open writes exactly one
/// record, the hold lease in `lease/`. A collector round of a second `App`
/// deletes no pack of the tag while the hold is there, also after the tag is
/// deleted.
#[test]
fn a_fixed_mount_takes_no_store_lock() {
    let _dog = watchdog("a_fixed_mount_takes_no_store_lock", Duration::from_secs(120));
    let clock = ManualClock::new();
    let app = manual_app(&clock);
    let (_dir, store) = tagged(&app);
    // The host branch drops `big.bin`: then only the tag names its chunks.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(matches!(handlers::handle_unlink(&started.fs, 1, "big.bin"), handlers::EmptyResult::Ok));
    unmount(started);
    let before = records(&store);

    let started = start(&app, &store, &StartArgs { root: Some("v1".into()), ..StartArgs::default() }, None).unwrap();
    assert!(started.fs.is_fixed());
    let after = records(&store);
    let new: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    let gone: Vec<&String> = before.keys().filter(|k| !after.contains_key(*k)).collect();
    assert!(gone.is_empty(), "the open removes no record: {gone:?}");
    assert_eq!(new.len(), 1, "the open writes one record: {new:?}");
    assert!(new[0].starts_with("lease/"), "the one record is the hold lease: {new:?}");

    // No store lock: the exclusive lock is free, and the shared one can be taken.
    assert!(!header::store_lock_held(&app, &store), "the fixed mount holds no store lock");
    let shared = header::lock_read_mount(&app, &store).expect("a reader takes the shared store lock beside the mount");
    drop(shared);
    header::refuse_beside_readers(&app, &store).expect("no reader lock is held");

    // `slicefs gc` on the same host, while the mount runs, through a second
    // `App` on the same clock. The tag is deleted first: the hold is then the
    // only thing that keeps `big.bin`.
    roots::delete(&app, &store, "v1", false, false).unwrap();
    let second = manual_app(&clock);
    let report = clock
        .drive(POLL, EXPIRE * 10, || slicefs_cli::gc::gc_report(&second, &store, &slicefs_cli::gc::GcOptions::default()))
        .unwrap_or_else(|e| panic!("gc beside a fixed mount: {e}"));
    eprintln!("gc beside the mount:\n{report}");
    let es = slicefs_cli::open::collector_store(&second, &store).unwrap();
    let collect = storage_engine::CollectOptions { grace: Duration::ZERO, ..storage_engine::CollectOptions::default() };
    let first = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    clock.advance(EXPIRE * 3);
    let done = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    assert_eq!((first.expired, first.packs, done.expired, done.packs), (0, 0, 0, 0), "the hold keeps the packs: {first:?} {done:?}");
    assert_eq!(read_all(&started.fs, "big.bin").as_deref(), Some(&pseudo_random(300_000, 7)[..]), "the collector kept the held commit");
    started.stop();

    // Control: with the mount stopped, its hold ends, and the collector frees
    // the pack of `big.bin`. So the rounds above kept it only for the hold.
    let freed = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    clock.advance(EXPIRE * 3);
    let freed2 = clock.drive(POLL, EXPIRE * 10, || storage_engine::collect(&es, &metadata::refs::SliceRefs, &collect)).unwrap();
    assert!(freed.packs + freed2.packs > 0, "with no hold the collector frees the pack of the deleted tag: {freed:?} {freed2:?}");
}

/// The `ro_compat` flag of the tests: a release that does not know it can
/// only read the store.
const RO: &str = "ro_compat test-ro-feature r-test";

/// CORR-02 unchanged: on a store with an unknown `ro_compat` flag
/// (`Access::ReadOnly`), `mount --root TAG` is refused with today's text and
/// writes nothing. A read-only branch mount of that store takes the shared
/// store lock and writes a hold lease.
#[test]
fn an_ro_compat_store_refuses_a_fixed_mount() {
    let dir = TempDir::new().unwrap();
    let src = source(dir.path());
    let store = dir.path().join("store");
    // A release that knows the flag makes the store and the tag.
    let knows = common::builder(slicefs::Config::default()).known_flag("test-ro-feature").build().unwrap();
    seed::run_seed_full(&knows, &store, &src, None, None, None, &[RO.to_string()]).unwrap();
    roots::clone(&knows, &store, &common::branch(), Some("v1"), RefKind::Tag, false).unwrap();

    let app = common::app(None);
    let before = records(&store);
    let err = match start(&app, &store, &StartArgs { root: Some("v1".into()), ..StartArgs::default() }, None) {
        Ok(started) => {
            started.stop();
            panic!("a mount of a tag of an ro_compat store must be refused");
        }
        Err(e) => e.to_string(),
    };
    assert_eq!(
        err,
        "a mount of a ref (--root) or of a temporary branch (--commit --temp) needs a store that this release can write; mount a branch with --branch NAME"
    );
    assert_eq!(records(&store), before, "the refusal writes nothing");

    // The read-only branch mount of CORR-02: the shared store lock and a hold.
    let started = start(&app, &store, &StartArgs::default(), None).unwrap();
    assert!(!started.fs.is_fixed(), "the read-only branch mount is not a fixed-commit mount");
    assert_eq!(started.fs.ttl(), SHORT_TTL);
    assert!(header::store_lock_held(&app, &store), "the read-only branch mount holds the shared store lock");
    let after = records(&store);
    let new: Vec<&String> = after.keys().filter(|k| !before.contains_key(*k)).collect();
    assert_eq!(new.len(), 1, "one new record: {new:?}");
    assert!(new[0].starts_with("lease/"), "the hold lease: {new:?}");
    assert_eq!(listing(&started.fs), vec!["a.txt".to_string(), "big.bin".to_string()]);
    assert_eq!(read_all(&started.fs, "a.txt").as_deref(), Some(&b"hello"[..]));
    started.stop();
    assert!(!header::store_lock_held(&app, &store), "the stop frees the store lock");
}
