//! Each backend passes the conformance suite of the storage layer (the L of
//! SOLID). The S3 backend connects through the same `S3Store` that
//! `crates/storage-s3/tests/emulator.rs` runs this suite on.

use std::path::Path;

use slicefs::{Backend, DirBackend, Location};
use storage::conformance;
use storage::TempScratch;

#[test]
fn the_directory_backend_passes_the_shared_store_suite() {
    let dir = tempfile::tempdir().unwrap();
    let at = Location::Dir(dir.path().join("store"));
    let home = Path::new("/nonexistent/home");
    conformance::shared(
        &|| {
            let parts = DirBackend.connect(&at, home).unwrap();
            (parts.packs, parts.values)
        },
        true,
    );
}

#[test]
fn the_scratch_folder_of_the_directory_backend_passes_the_scratch_suite() {
    let dir = tempfile::tempdir().unwrap();
    let parts = DirBackend.connect(&Location::Dir(dir.path().join("store")), Path::new("/nonexistent/home")).unwrap();
    std::fs::create_dir_all(&parts.scratch).unwrap();
    conformance::scratch(&TempScratch::new(&parts.scratch));
}

/// The entries of the root of a store, with a `/` after a folder.
fn root_entries(root: &Path) -> std::collections::BTreeSet<String> {
    std::fs::read_dir(root)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            if e.file_type().unwrap().is_dir() { format!("{name}/") } else { name }
        })
        .collect()
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: std::time::Duration) -> std::sync::mpsc::Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// The folder of the store index (research F15, R8, Pitfall 4): on a
/// directory store with no index, a read-only open of a tag and a branch open
/// make no new entry in the root of the store (no `sindex/`, no
/// `lock-sindex`). A round of the collector with the index build makes them
/// with its first key. The store has its engine spaces before and after, and
/// the root has only engine entries.
#[test]
fn a_directory_store_gets_the_index_folder_only_with_its_first_key() {
    use slicefs::backend::dir::{has_engine_spaces, only_engine_entries};
    use std::sync::Arc;
    use std::time::Duration;
    use storage_engine::conformance::TestRefs;
    use storage_engine::store_index::{IndexCfg, StoreIndex};
    use storage_engine::{Clock, CollectOptions, ManualClock, Reader, Store, Take, Writer, collect};

    let _dog = watchdog("a_directory_store_gets_the_index_folder_only_with_its_first_key", std::time::Duration::from_secs(120));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("store");
    let parts = DirBackend.connect(&Location::Dir(root.clone()), Path::new("/nonexistent/home")).unwrap();
    let mut store = Store::new(parts.packs, parts.values, parts.scratch);
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    store.clock = c;
    // A tag of a few objects and a branch from it.
    let w = Writer::open(&store).unwrap();
    let ids: Vec<_> = (0..20u8).map(|k| w.put(&[k; 3000]).unwrap()).collect();
    let refs: Vec<_> = ids.iter().map(|i| (*i, 0)).collect();
    let top = w.put_node(&storage_engine::conformance::node(&ids), &refs).unwrap();
    w.publish("t", top, 1, b"").unwrap();
    w.close().unwrap();
    let r = Reader::open_tag(&store, "t", true).unwrap();
    let commit = r.commit().clone();
    Writer::open_branch_from(&store, "main", &r, (commit.root, commit.kind), b"", &mut |_, _| Ok(()), &Take::plain()).unwrap().close().unwrap();
    r.close().unwrap();
    let before = root_entries(&root);
    assert!(has_engine_spaces(&root), "{before:?}");
    assert!(!before.contains("sindex/") && !before.contains("lock-sindex"), "{before:?}");

    // A read-only open of the tag, with a read, and a branch open.
    let r = Reader::open_tag(&store, "t", false).unwrap();
    assert_eq!(r.get(&ids[3]).unwrap(), vec![3u8; 3000]);
    r.close().unwrap();
    let w = Writer::open_branch_with(&store, "main", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    assert!(w.store_index().is_none(), "no index: the full read");
    w.close().unwrap();
    assert_eq!(root_entries(&root), before, "the opens made no entry in the root");
    assert!(StoreIndex::open(&store, IndexCfg::default()).unwrap().is_none());
    assert_eq!(root_entries(&root), before, "a look for the index made no entry in the root");

    // The first key: a round with the index build.
    let o = CollectOptions { index_build: true, ..CollectOptions::default() };
    clock.drive(Duration::from_secs(1), Duration::from_secs(3600), || collect(&store, &TestRefs, &o).unwrap());
    let after = root_entries(&root);
    assert!(after.contains("sindex/") && after.contains("lock-sindex"), "{after:?}");
    assert_eq!(after.len(), before.len() + 2, "{before:?} {after:?}");
    assert!(has_engine_spaces(&root) && only_engine_entries(&root).unwrap(), "{after:?}");
    let w = Writer::open_branch_with(&store, "main", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    assert!(w.store_index().is_some(), "the branch open uses the index");
    assert_eq!(w.get(&ids[5]).unwrap(), vec![5u8; 3000]);
    w.close().unwrap();
}
