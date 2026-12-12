//! The key of a pack is the hash of its bytes (#281, #419): a pack is at
//! `pack/<h2>/<hex>` in the store, and two writers that store equal objects
//! never share a key.
//!
//! Each test runs on a `ManualClock` and has a real-time watchdog.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use storage::SharedDir;
use storage_engine::conformance::blob;
use storage_engine::{Clock, ManualClock, ObjectId, Reader, Store, Writer, key_of};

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

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A store on the directory `dir`, on the clock `clock`.
fn dir_store(dir: &Path, clock: &Arc<ManualClock>) -> Store {
    let d = Arc::new(SharedDir::open(&dir.join("store")).unwrap());
    let scratch = dir.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut s = Store::new(d.clone(), d, scratch);
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s
}

/// Each file under `pack/`: its `<h2>`, its `<hex>` and its bytes.
fn pack_files(store: &Path) -> Vec<(String, String, Vec<u8>)> {
    let mut out = Vec::new();
    for sub in std::fs::read_dir(store.join("pack")).unwrap() {
        let sub = sub.unwrap();
        let h2 = sub.file_name().into_string().unwrap();
        assert!(sub.file_type().unwrap().is_dir(), "pack/{h2} is no folder");
        for f in std::fs::read_dir(sub.path()).unwrap() {
            let f = f.unwrap();
            let name = f.file_name().into_string().unwrap();
            out.push((h2.clone(), name, std::fs::read(f.path()).unwrap()));
        }
    }
    out
}

#[test]
fn a_pack_is_stored_under_the_hash_of_its_bytes() {
    let _dog = watchdog("a_pack_is_stored_under_the_hash_of_its_bytes", Duration::from_secs(120));
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::new();
    let s = dir_store(dir.path(), &clock);
    let objects: Vec<Vec<u8>> = (0..20).map(blob).collect();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let ids: Vec<ObjectId> = objects.iter().map(|o| w.put(o).unwrap()).collect();
    w.flush().unwrap();
    w.commit(ids[0], 0, b"").unwrap();
    w.close().unwrap();

    let files = pack_files(&dir.path().join("store"));
    assert!(!files.is_empty(), "no pack");
    for (h2, name, bytes) in &files {
        assert_eq!(h2.len(), 2, "pack/{h2}/{name}: <h2> has 2 characters");
        assert_eq!(name.len(), 66, "pack/{h2}/{name}: <hex> has 66 characters");
        assert!(name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "pack/{h2}/{name}");
        assert_eq!(*h2, name[2..4], "pack/{h2}/{name}: <h2> is characters 3 and 4 of <hex>");
        assert_eq!(hex(&key_of(s.hasher, bytes).0), *name, "pack/{h2}/{name}: the key is the hash of the bytes");
    }

    // Another store handle on the same folder reads all objects back.
    let again = dir_store(dir.path(), &clock);
    let r = Reader::open_branch(&again, "b", false).unwrap();
    for (o, id) in objects.iter().zip(&ids) {
        assert_eq!(r.get(id).unwrap(), *o);
    }
    r.close().unwrap();
}
