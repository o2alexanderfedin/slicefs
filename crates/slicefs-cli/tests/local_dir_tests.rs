//! CR-01 of the Phase 41 review: one `--local-dir` serves many stores, and the
//! host-local files of one store never meet those of another.
//!
//! Two directory stores share one `--local-dir` and one branch name (the
//! default branch is the host name, so two stores on one host have the same
//! one). The open of the branch of the second store must not set aside the
//! journal of the first, and the records of the first store must replay when it
//! is opened again. These tests select `--local-dir` for the whole process, so
//! they are in a test binary of their own and run one at a time.

use std::path::Path;
use std::sync::{Arc, Mutex};

use slicefs_cli::{content, host};
use tempfile::TempDir;

const BRANCH: &str = "h1";

static SERIAL: Mutex<()> = Mutex::new(());

/// Opens the branch [`BRANCH`] of `store` for writing, with its journal in the
/// folder of the store in `--local-dir`.
fn open(store: &Path) -> (metadata::store_io::StoreIo, Arc<storage_engine::BranchLog>) {
    content::store_io_on_branch(store, BRANCH, None, None).unwrap()
}

/// The records of the journal of `store` that no commit has.
fn pending(store: &Path) -> usize {
    let (io, log) = open(store);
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
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    let (a, b, local) = (dir.path().join("a"), dir.path().join("b"), dir.path().join("local"));
    host::select(Some(BRANCH.into()), Some(local.clone()), None);

    // Store a: a record is synced, and the process dies before a commit.
    {
        let (io, log) = open(&a);
        log.append(b"acknowledged write of store a").unwrap();
        log.sync().unwrap();
        drop(log);
        drop(io);
    }

    // Store b, the same branch name and the same --local-dir.
    {
        let (io, log) = open(&b);
        assert!(log.set_aside().is_none(), "the open of store b set aside a journal: {:?}", log.set_aside());
        let cs = Arc::clone(io.store());
        drop(log);
        drop(io);
        cs.close().unwrap();
    }

    // Store a again: its record is still there to replay.
    assert_eq!(pending(&a), 1, "the acknowledged record of store a is not replayed");
    assert_ne!(content::journal_dir(&a, None), content::journal_dir(&b, None));
    assert!(content::journal_dir(&a, None).starts_with(&local));
}

#[test]
fn the_folder_of_a_store_does_not_depend_on_how_its_path_is_written() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    let local = dir.path().join("local");
    host::select(Some(BRANCH.into()), Some(local.clone()), None);
    let store = dir.path().join("s");
    // Before the store is made, and through `..` and a symlink after.
    let before = content::journal_dir(&store, None);
    std::fs::create_dir_all(&store).unwrap();
    std::os::unix::fs::symlink(&store, dir.path().join("link")).unwrap();
    assert_eq!(content::journal_dir(&store, None), before);
    assert_eq!(content::journal_dir(&dir.path().join("x/../s"), None), before);
    assert_eq!(content::journal_dir(&dir.path().join("link"), None), before);
    // The name has no part of the path in it.
    let name = before.file_name().unwrap().to_string_lossy().into_owned();
    let hex = name.strip_prefix("store-").unwrap_or_else(|| panic!("{name}"));
    assert!(hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    assert_eq!(before.parent(), Some(local.as_path()));
    // The `local` folder of the store itself is the store's own folder: the
    // option names the default folder.
    host::select(Some(BRANCH.into()), Some(store.join("local")), None);
    assert_eq!(content::journal_dir(&store, None), store.join("local"));
    assert_eq!(content::journal_dir(&dir.path().join("link"), None), store.join("local"));
}

/// The machine id file must be outside all of `--local-dir`, not only outside
/// the folder of the store in it: a copy of `--local-dir` would carry the id.
#[test]
fn a_machine_id_file_in_the_local_dir_is_refused() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = TempDir::new().unwrap();
    let (store, local) = (dir.path().join("s"), dir.path().join("local"));
    std::fs::create_dir_all(&local).unwrap();
    let file = local.join("machine-id");
    std::fs::write(&file, "0123456789abcdef0123456789abcdef\n").unwrap();
    host::select(Some(BRANCH.into()), Some(local.clone()), Some(file));
    let e = content::store_io_on_branch(&store, BRANCH, None, None).map(drop).unwrap_err();
    host::select(Some(BRANCH.into()), Some(local), None);
    assert!(e.to_string().contains("inside the store or its journal folder"), "{e}");
}
