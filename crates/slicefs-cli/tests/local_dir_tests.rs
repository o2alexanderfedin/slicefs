//! CR-01 of the Phase 41 review: one `--local-dir` serves many stores, and the
//! host-local files of one store never meet those of another.
//!
//! Two directory stores share one `--local-dir` and one branch name (the
//! default branch is the host name, so two stores on one host have the same
//! one). The open of the branch of the second store must not set aside the
//! journal of the first, and the records of the first store must replay when it
//! is opened again. Each machine of a test is an `App` with its own
//! `--local-dir`.

pub mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slicefs::{App, Config, HostPlaces, Location};
use tempfile::TempDir;

const BRANCH: &str = "h1";

/// The services of a machine with the branch [`BRANCH`], the `--local-dir`
/// `local` and the machine id file `file`.
fn machine(local: &Path, file: Option<&Path>) -> App {
    let mut c = Config::builder().branch(BRANCH).local_dir(local);
    if let Some(f) = file {
        c = c.machine_id_file(f);
    }
    common::builder(c.build().unwrap()).build().unwrap()
}

/// The journal folder of `store` on the machine `app`.
fn journal(app: &App, store: &Path) -> PathBuf {
    app.journal_dir(&Location::parse(store).unwrap(), None)
}

/// Opens the branch [`BRANCH`] of `store` for writing on the machine `app`,
/// with its journal in the folder of the store in its `--local-dir`.
fn open(app: &App, store: &Path) -> std::io::Result<(metadata::store_io::StoreIo, Arc<storage_engine::BranchLog>)> {
    slicefs_cli::open::store_io_on_branch(app, store, BRANCH, None, None)
}

/// The records of the journal of `store` that no commit has.
fn pending(app: &App, store: &Path) -> usize {
    let (io, log) = open(app, store).unwrap();
    let mut n = 0;
    log.replay(&mut |_, _| {
        n += 1;
        Ok(())
    })
    .unwrap();
    let cs = Arc::clone(io.store());
    drop(log);
    drop(io);
    cs.close().unwrap();
    n
}

#[test]
fn a_second_store_in_one_local_dir_keeps_the_journal_of_the_first() {
    let dir = TempDir::new().unwrap();
    let (a, b, local) = (dir.path().join("a"), dir.path().join("b"), dir.path().join("local"));
    let app = machine(&local, None);

    // Store a: a record is synced, and the process dies before a commit.
    {
        let (io, log) = open(&app, &a).unwrap();
        log.append(b"acknowledged write of store a").unwrap();
        log.sync().unwrap();
        drop(log);
        drop(io);
    }

    // Store b, the same branch name and the same --local-dir.
    {
        let (io, log) = open(&app, &b).unwrap();
        assert!(log.set_aside().is_none(), "the open of store b set aside a journal: {:?}", log.set_aside());
        let cs = Arc::clone(io.store());
        drop(log);
        drop(io);
        cs.close().unwrap();
    }

    // Store a again: its record is still there to replay.
    assert_eq!(pending(&app, &a), 1, "the acknowledged record of store a is not replayed");
    assert_ne!(journal(&app, &a), journal(&app, &b));
    assert!(journal(&app, &a).starts_with(&local));
}

#[test]
fn the_folder_of_a_store_does_not_depend_on_how_its_path_is_written() {
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    let app = machine(&local, None);
    let store = dir.path().join("s");
    // Before the store is made, and through `..` and a symlink after.
    let before = journal(&app, &store);
    std::fs::create_dir_all(&store).unwrap();
    std::os::unix::fs::symlink(&store, dir.path().join("link")).unwrap();
    assert_eq!(journal(&app, &store), before);
    assert_eq!(journal(&app, &dir.path().join("x/../s")), before);
    assert_eq!(journal(&app, &dir.path().join("link")), before);
    // The name has no part of the path in it.
    let name = before.file_name().unwrap().to_string_lossy().into_owned();
    let hex = name.strip_prefix("store-").unwrap_or_else(|| panic!("{name}"));
    assert!(hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    assert_eq!(before.parent(), Some(local.as_path()));
    // The `local` folder of the store itself is the store's own folder: the
    // option names the default folder (a second machine, with that option).
    let own = machine(&store.join("local"), None);
    assert_eq!(journal(&own, &store), store.join("local"));
    assert_eq!(journal(&own, &dir.path().join("link")), store.join("local"));
}

/// The machine id file must be outside all of `--local-dir`, not only outside
/// the folder of the store in it: a copy of `--local-dir` would carry the id.
#[test]
fn a_machine_id_file_in_the_local_dir_is_refused() {
    let dir = TempDir::new().unwrap();
    let (store, local) = (dir.path().join("s"), dir.path().join("local"));
    std::fs::create_dir_all(&local).unwrap();
    let file = local.join("machine-id");
    std::fs::write(&file, "0123456789abcdef0123456789abcdef\n").unwrap();
    let e = open(&machine(&local, Some(&file)), &store).map(drop).unwrap_err();
    assert!(e.to_string().contains("inside the store or its journal folder"), "{e}");
}
