//! `run_mount(app, &MountOptions)`: the options of `slicefs mount` in one
//! struct, the order of the pre-flight checks, and the store opens on the
//! `App` that the caller gives.
//!
//! No test here mounts: each one stops in the pre-flight steps, before the
//! FUSE session.

pub mod common;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use slicefs::{App, Backend, Config, Location, Parts};
use slicefs_cli::filesystem::DirtyConfig;
use slicefs_cli::mount::{run_mount, MountOptions, StartArgs};

/// The text of the error of the backend below.
const NO_CONNECT: &str = "test backend: no connect";

/// A directory backend that counts its connects and refuses each one.
#[derive(Default)]
struct Refusing {
    connects: AtomicUsize,
}

impl Backend for Refusing {
    fn scheme(&self) -> &str {
        ""
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        slicefs::DirBackend.home_key(at)
    }

    fn connect(&self, _at: &Location, _home: &Path) -> io::Result<Parts> {
        self.connects.fetch_add(1, Ordering::SeqCst);
        Err(io::Error::other(NO_CONNECT))
    }
}

/// The directory backend with the store of another directory: a store that
/// only an `App` with this backend can open at its path.
struct Redirect {
    to: std::path::PathBuf,
    connects: AtomicUsize,
}

impl Backend for Redirect {
    fn scheme(&self) -> &str {
        ""
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        slicefs::DirBackend.home_key(at)
    }

    fn connect(&self, _at: &Location, home: &Path) -> io::Result<Parts> {
        self.connects.fetch_add(1, Ordering::SeqCst);
        slicefs::DirBackend.connect(&Location::Dir(self.to.clone()), home)
    }
}

/// The files of `dir`, sorted (none when it is not there).
fn listing(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = std::fs::read_dir(dir).map(|r| r.map(|e| e.unwrap().file_name()).collect()).unwrap_or_default();
    names.sort();
    names
}

/// A seeded store in `dir/real` with the file `a.txt`, and a decoy store
/// path `dir/decoy` with empty engine folders. An `App` whose backend
/// connects the decoy to the seeded store.
fn redirected(dir: &Path) -> (std::path::PathBuf, Arc<Redirect>, App) {
    let app = common::app(None);
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), b"from the real store").unwrap();
    let real = dir.join("real");
    slicefs_cli::test_flow::create_seed_clone(&app, &real, &src, "base", None).unwrap();
    let decoy = dir.join("decoy");
    for d in ["pack", "name"] {
        std::fs::create_dir_all(decoy.join(d)).unwrap();
    }
    let redirect = Arc::new(Redirect { to: real, connects: AtomicUsize::new(0) });
    let app = App::builder(Config::default()).backend(redirect.clone()).build().unwrap();
    (decoy, redirect, app)
}

/// The bytes of the file `name` in the root of a started mount.
fn read_file(started: &slicefs_cli::mount::Started, name: &str) -> Vec<u8> {
    let (ino, attr) = started.fs.test_lookup(1, name).unwrap_or_else(|e| panic!("{name}: errno {e}"));
    started.fs.test_read(ino, 0, attr.size as u32).unwrap()
}

fn app() -> App {
    App::new(Config::default()).unwrap()
}

/// The options of a mount of `store` at `mountpoint`, with valid dirty values.
fn options(store: &Path, mountpoint: &Path) -> MountOptions {
    MountOptions { store: store.to_path_buf(), mountpoint: mountpoint.to_path_buf(), start: StartArgs { dirty: DirtyConfig::default(), ..StartArgs::default() }, ..MountOptions::default() }
}

/// The default options hold the default setup of a mount: a test sets the
/// fields that it needs and takes the rest.
#[test]
fn the_default_options_hold_the_default_start_args() {
    let o = MountOptions::default();
    assert_eq!((o.workers, o.backend.as_deref(), o.force, o.cache_size, o.json), (None, None, false, 0, false));
    assert_eq!(format!("{:?}", o.start), format!("{:?}", StartArgs::default()));
}

/// Bad dirty values stop the mount first: the mount point is not made.
#[test]
fn bad_dirty_values_are_refused_before_the_mount_point_is_made() {
    let dir = tempfile::tempdir().unwrap();
    let mnt = dir.path().join("mnt");
    let mut opts = options(&dir.path().join("store"), &mnt);
    opts.start.dirty = DirtyConfig { budget: 8 << 20, limit: 16 << 20, ..DirtyConfig::default() };
    let err = run_mount(&app(), &opts).expect_err("the dirty values are refused").to_string();
    assert!(err.contains("16777216") && err.contains("8388608"), "{err}");
    assert!(!mnt.exists(), "the mount point was not made ({err})");
}

/// `--workers 0` stops the mount before the mount point is made.
#[test]
fn zero_workers_are_refused_before_the_mount_point_is_made() {
    let dir = tempfile::tempdir().unwrap();
    let mnt = dir.path().join("mnt");
    let opts = MountOptions { workers: Some(0), ..options(&dir.path().join("store"), &mnt) };
    let err = run_mount(&app(), &opts).expect_err("0 workers are refused").to_string();
    assert!(err.contains("--workers must be at least 1"), "{err}");
    assert!(!mnt.exists(), "the mount point was not made ({err})");
}

/// The header check of the pre-flight opens the store through the `App` of
/// the caller: its backend refuses the connect, and the mount stops with that
/// error, after the mount point is made.
#[test]
fn the_header_check_opens_the_store_through_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    // An engine folder: the header read opens the store only when it is there.
    std::fs::create_dir_all(store.join("name")).unwrap();
    let mnt = dir.path().join("mnt");
    let backend = Arc::new(Refusing::default());
    let app = App::builder(Config::default()).backend(backend.clone()).build().unwrap();
    let err = run_mount(&app, &options(&store, &mnt)).expect_err("the backend refuses the connect").to_string();
    assert!(err.contains(NO_CONNECT), "{err}");
    assert!(backend.connects.load(Ordering::SeqCst) >= 1, "the App opened the store");
    assert!(mnt.is_dir(), "the mount point is made before the header check");
}

/// `start` opens the store only through the `App` that it gets: a
/// writable mount and a read-only mount of the decoy path show the file of the
/// seeded store, and no pack or name is written in the decoy. An open around
/// the `App` would read the decoy, which has no header and no branch.
#[test]
fn start_opens_the_store_through_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let (decoy, redirect, app) = redirected(dir.path());
    let before = (listing(&decoy.join("pack")), listing(&decoy.join("name")));
    for read_only in [false, true] {
        let args = StartArgs { read_only, gc_interval_secs: if read_only { 0 } else { 3600 }, ..StartArgs::default() };
        let started = slicefs_cli::mount::start(&app, &decoy, &args, None).unwrap_or_else(|e| panic!("read_only {read_only}: {e}"));
        assert_eq!(read_file(&started, "a.txt"), b"from the real store", "read_only {read_only}");
        started.stop();
    }
    assert!(redirect.connects.load(Ordering::SeqCst) >= 2, "the App opened the store");
    assert_eq!((listing(&decoy.join("pack")), listing(&decoy.join("name"))), before, "no open went around the App");
}
