//! The end of a seed is a published snapshot: the commit of the tag that the
//! seed makes has a snapshot metadata object, and the store header (the tag
//! `sys/format`) has none (OBJ-02, D-16).

pub mod common;

use std::sync::mpsc;
use std::time::Duration;

use slicefs_cli::seed;
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(120);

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

#[test]
fn seed_ends_with_a_snapshot_object() {
    let _dog = watchdog("seed_ends_with_a_snapshot_object", LIMIT);
    let app = common::app(None);
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(src.join("sub")).unwrap();
    std::fs::write(src.join("a.txt"), b"hello").unwrap();
    std::fs::write(src.join("sub").join("b.bin"), vec![7u8; 100_000]).unwrap();
    let store = dir.path().join("store");
    slicefs_cli::store_create::create(&app, &store, &slicefs_cli::store_create::Request::default()).unwrap();
    seed::run_seed_opts(&app, &store, &src, &seed::SeedOptions { name: "t".to_owned(), ..seed::SeedOptions::default() }).unwrap();

    let es = chunk_store::engine::dir_store(&store).unwrap();
    let snap = es.tag("t").unwrap().snap.expect("the commit of the tag has a snapshot object");
    assert_eq!(es.tag("sys/format").unwrap().snap, None, "the store header has none");
    let mut listed = Vec::new();
    es.packs
        .snap_each(&mut |n| {
            listed.push(n);
            Ok(())
        })
        .unwrap();
    // The objects of the store index (on by default since plan 57-08, D8)
    // are in snap/ too after a collector round. A filter object has a form of
    // its own and no snapshot role: they are left out by the names that the
    // index gives.
    if let Some(ix) = storage_engine::store_index::StoreIndex::open(&es, storage_engine::store_index::IndexCfg::default()).unwrap() {
        let index: Vec<storage::SnapName> = ix.manifest().objects().collect();
        listed.retain(|n| !index.contains(n));
    }
    // The other objects of snap/ are the pack-list objects of commits (role
    // 1 or 2, D-10): the one of the `sys/format` tag here.
    let role = |name: storage::SnapName| {
        let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
            es.packs.snap_read(name, off, buf)?;
            Ok(())
        };
        storage_engine::snapshot::SnapshotReader::open(read, name.len, es.hasher).unwrap().role()
    };
    listed.retain(|n| role(*n) == storage_engine::snapshot::ROLE_SNAP);
    assert_eq!(listed, vec![snap], "one snapshot object, the one of the tag");

    // The commit of the tag reads back through its snapshot object.
    let r = storage_engine::Reader::open_tag(&es, "t", false).unwrap();
    let cs = slicefs_cli::open::open_read_only(&app, &store).unwrap();
    let head = metadata::commit::read_head(&cs, r.commit()).unwrap();
    assert_eq!(head.commit.0, r.commit().root.0);
    assert!(r.get(&r.commit().root).is_ok(), "the commit object reads from the snapshot object");
}
