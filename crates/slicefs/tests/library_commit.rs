//! A program uses SliceFS as a library, configured in code only (DI-05): it
//! opens a store, puts an object on a branch, commits, and reads it back.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use slicefs::{App, Backend, Config, DirBackend, HostPlaces, Location, OpenMode, Parts, StoreOpener};
use storage_engine::conformance::VirtualClock;
use storage_engine::{BranchLog, Clock, DirHome, OpenOptions, Reader, Tuning};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Short lease times, given in code.
fn short() -> Tuning {
    Tuning { renew: Duration::from_millis(200), poll: Duration::from_millis(50), expire: Duration::from_secs(2), ..Tuning::default() }
}

#[test]
fn a_library_opens_a_store_commits_and_reads_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let config = Config::builder().branch("lib").local_dir(dir.path().join("local")).build()?;
    let app = App::builder(config).tuning(short()).build()?;
    let at = Location::Dir(dir.path().join("store"));
    let store = app.open_store(&at, &OpenMode::bare())?;
    assert_eq!(store.t.expire, Duration::from_secs(2), "the store has the tuning of the App");

    let branch = app.branch()?;
    let home = DirHome::with_ids(&app.journal_dir(&at, None), app.host_ids(&at, None)?);
    let (writer, log) = BranchLog::open_with(&store, &branch, &home, &OpenOptions::default())?;
    let root = writer.put(b"an object of the library test")?;
    let lsn = log.append(b"put")?;
    let commit = log.commit(&writer, root, 0, b"", Some(lsn))?;
    drop((writer, log));

    let reader = Reader::open_branch(&store, "lib", false)?;
    assert_eq!(reader.commit().root, commit.root);
    assert_eq!(reader.get(&root)?, b"an object of the library test");
    // The journal is in the folder of this store in the local folder of the config.
    assert!(app.journal_dir(&at, None).starts_with(dir.path().join("local")));
    Ok(())
}

/// A backend of the user: the directory backend, and a count of its connects.
struct Counting {
    connects: AtomicUsize,
}

impl Backend for Counting {
    fn scheme(&self) -> &str {
        ""
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        DirBackend.home_key(at)
    }

    fn connect(&self, at: &Location, home: &Path) -> std::io::Result<Parts> {
        self.connects.fetch_add(1, Ordering::SeqCst);
        DirBackend.connect(at, home)
    }
}

#[test]
fn the_store_uses_the_clock_and_the_backend_of_the_user() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let backend = Arc::new(Counting { connects: AtomicUsize::new(0) });
    let clock: Arc<dyn Clock> = Arc::new(VirtualClock::default());
    let app = App::builder(Config::builder().branch("lib").build()?).clock(Arc::clone(&clock)).backend(backend.clone()).build()?;
    let store = app.open_store(&Location::Dir(dir.path().join("store")), &OpenMode::bare())?;
    assert!(Arc::ptr_eq(&store.clock, &clock), "the store has the clock of the App");
    assert_eq!(backend.connects.load(Ordering::SeqCst), 1, "the store came from the backend of the App");
    Ok(())
}
