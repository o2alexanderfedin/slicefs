//! Refs on engine names (`metadata::names::RefMap`) over a directory store.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chunk_store::ChunkStore;
use metadata::commit::read_head;
use metadata::names::{check_user_name, Copied, Fresh, LogItem, NameError, Props, RefError, RefId, RefKind, RefMap};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, WalConfig};
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use tempfile::TempDir;

const NODE: [u8; 16] = [7; 16];

/// The sync of every store and journal of these tests: none (see [`Guard`]).
/// Every opener of a test folder uses it: a handle of another sync replaces
/// the shared handle of the folder.
const SYNC: storage::FileSync = storage::FileSync::Skip;

/// The real-time bound of one test (see [`Guard`]).
const DOG: std::time::Duration = std::time::Duration::from_secs(120);

/// The guard of one test: a real-time watchdog, and the check that the test
/// made no disk sync (#907, #908).
///
/// The watchdog aborts the process when the guard is not dropped after
/// `limit`, so a hang fails CI and does not block it.
///
/// At its drop (the end of the test, after the drop of the stores) the guard
/// checks that the thread of the test made no disk sync. The stores are in
/// temporary folders and no test crashes the system, so they use
/// `FileSync::Skip` ([`SYNC`]). With full syncs the real time of a test
/// follows the disk of the host: under disk load all tests of a file slow
/// down at the same time (#907, as #463 and #728). The counter is per
/// thread: work on another thread (a collector round) checks its own count.
struct Guard {
    _dog: std::sync::mpsc::Sender<()>,
    syncs: u64,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let made = storage::syncs_on_this_thread() - self.syncs;
        if !std::thread::panicking() {
            assert_eq!(made, 0, "the test made {made} disk syncs on its thread: its real time follows the disk (#907)");
        }
    }
}

fn watchdog(name: &'static str, limit: std::time::Duration) -> Guard {
    let syncs = storage::syncs_on_this_thread();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    Guard { _dog: tx, syncs }
}

fn map(dir: &Path) -> RefMap {
    let opts = metadata::refs::options();
    let store = ChunkStore::prepare(chunk_store::engine::dir_store_with(dir, SYNC).unwrap(), &opts).unwrap();
    RefMap::new(store, opts, dir.to_path_buf(), NODE, None)
}

fn fresh(n: u8) -> Fresh {
    Fresh { ms: 1_700_000_000_000 + u64::from(n) * 1000, rand: [n; 10] }
}

/// A branch `name` that a writer made with `files` files, one commit after
/// each. Its note is that of a branch made by `RefMap` (`props`).
fn source(dir: &Path, name: &str, files: &[&str]) -> Props {
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [9; 10]), RefKind::Branch, 1_700_000_000);
    props.name = Some(name.to_owned());
    let (io, log) = StoreIo::open_on_with(dir, name, SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(io)));
    meta.attach_refs(RefsInit { node_id: NODE, head: None, note: props.encode().unwrap() });
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    for (i, f) in files.iter().enumerate() {
        let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        meta.link(1, f, ino).unwrap();
        meta.commit().unwrap();
        assert!(meta.head_commit().is_some(), "commit {i}");
    }
    meta.shutdown_wal().unwrap();
    drop(meta);
    cs.close().unwrap();
    props
}

/// The names in the root directory of the tree that `info` names.
fn files_of(refs: &RefMap, info: &metadata::names::RefInfo) -> Vec<String> {
    let cs = refs.open_front(info).unwrap();
    let head = read_head(&cs, &info.head).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
    let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let mut names: Vec<String> = meta.list_directory(1).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
    names.sort();
    let _ = cs.close();
    names
}

#[test]
fn refs_live_in_engine_names() {
    let _dog = watchdog("refs_live_in_engine_names", DOG);
    let dir = TempDir::new().unwrap();
    let refs = map(dir.path());
    let named = refs.create_branch(Some("feature"), BTreeMap::new(), None, fresh(1)).unwrap();
    let unnamed = refs.create_branch(None, BTreeMap::new(), None, fresh(2)).unwrap();
    assert_eq!((named.kind, named.engine_name.as_str()), (RefKind::Branch, "feature"));
    assert_eq!(unnamed.engine_name, unnamed.id.to_string(), "a branch with no name is named by its UUID");
    assert!(named.damaged.is_none() && unnamed.damaged.is_none());
    // The engine has the names, and the note holds the properties.
    let store = refs.store();
    assert_eq!(Props::decode(&store.branch("feature").unwrap().note).unwrap(), named.props);
    assert_eq!(store.branch("feature").unwrap().kind, metadata::kinds::K_COMMIT);
    let listed: Vec<String> = refs.list_all().unwrap().into_iter().map(|r| r.engine_name).collect();
    assert_eq!(listed.len(), 2);
    assert!(listed.contains(&"feature".to_owned()) && listed.contains(&unnamed.id.to_string()));
    // The branch is empty, and it is free.
    assert!(files_of(&refs, &named).is_empty());
    assert!(!refs.is_leased(&named).unwrap());
    // A second branch of the same name is refused, and nothing changes.
    assert!(matches!(refs.create_branch(Some("feature"), BTreeMap::new(), None, fresh(3)), Err(RefError::NameTaken(_))));
    assert_eq!(refs.list_all().unwrap().len(), 2);
    // Delete: a tombstone. The name is taken until the collector frees it.
    refs.delete(&named).unwrap();
    assert!(matches!(store.branch("feature"), Err(storage_engine::Error::NotFound)));
    assert!(matches!(refs.create_branch(Some("feature"), BTreeMap::new(), None, fresh(4)), Err(RefError::NameTaken(_))));
    assert_eq!(refs.list_all().unwrap().len(), 1);
    // The reserved prefixes.
    for name in ["pin/x", "tmp/x", "sys/x"] {
        let e = refs.create_branch(Some(name), BTreeMap::new(), None, fresh(5)).unwrap_err();
        assert!(matches!(e, RefError::Name(NameError::Reserved)), "{name}");
        assert!(e.to_string().contains("are reserved"));
        assert_eq!(check_user_name(name), Err(NameError::Reserved));
    }
    assert!(store.branch("pin/x").is_err() && store.branch("sys/x").is_err(), "nothing was made");
}

#[test]
fn a_selector_finds_a_ref_by_name_or_by_id_prefix() {
    let _dog = watchdog("a_selector_finds_a_ref_by_name_or_by_id_prefix", DOG);
    let dir = TempDir::new().unwrap();
    let refs = map(dir.path());
    let a = refs.create_branch(Some("alpha"), BTreeMap::new(), None, fresh(1)).unwrap();
    let b = refs.create_branch(None, BTreeMap::new(), None, fresh(2)).unwrap();
    assert_eq!(refs.resolve("alpha", |_| true).unwrap().id, a.id);
    assert_eq!(refs.resolve(&a.id.to_string(), |_| true).unwrap().id, a.id);
    assert_eq!(refs.resolve(&b.id.hex()[..14], |_| true).unwrap().id, b.id);
    assert!(matches!(refs.resolve("nothing", |_| true), Err(RefError::Select(_))));
    assert!(matches!(refs.resolve("alpha", |k| k == RefKind::Tag), Err(RefError::Select(_))));
}

#[test]
fn a_branch_that_a_writer_holds_cannot_be_deleted() {
    let _dog = watchdog("a_branch_that_a_writer_holds_cannot_be_deleted", DOG);
    let dir = TempDir::new().unwrap();
    let refs = map(dir.path());
    let made = refs.create_branch(Some("held"), BTreeMap::new(), None, fresh(1)).unwrap();
    // A writer of the branch, as a mount holds it.
    let (_io, _log) = StoreIo::open_on_with(dir.path(), "held", SYNC).unwrap();
    assert!(refs.is_leased(&made).unwrap());
    let e = refs.delete(&made).unwrap_err();
    assert!(matches!(e, RefError::Busy(_)), "{e}");
}

/// WR-04 of the Phase 53 review: a branch record that does not read is an
/// error of the lease read, not "no lease"; a name with no record is no
/// lease.
#[test]
fn a_lease_record_that_does_not_read_is_an_error() {
    let _dog = watchdog("a_lease_record_that_does_not_read_is_an_error", DOG);
    let dir = TempDir::new().unwrap();
    let refs = map(dir.path());
    assert!(!refs.branch_leased("nothing").unwrap(), "no record: no lease");
    refs.store().values.swap(storage::Space::Branch, "broken", None, b"not a branch record").unwrap();
    let e = refs.branch_leased("broken").unwrap_err();
    assert!(e.to_string().contains("the lease of the branch broken cannot be read"), "{e}");
}

#[test]
fn clone_reads_back_whole() {
    let _dog = watchdog("clone_reads_back_whole", DOG);
    let dir = TempDir::new().unwrap();
    let props = source(dir.path(), "src", &["a", "b", "c"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    assert_eq!(src.id, props.id);
    let branch = refs.clone_ref(&src, RefKind::Branch, Some("copy"), fresh(1)).unwrap();
    assert_eq!((branch.kind, branch.props.parent), (RefKind::Branch, Some(src.id)));
    assert_eq!(files_of(&refs, &branch), ["a", "b", "c"]);
    let tag = refs.clone_ref(&src, RefKind::Tag, Some("v1"), fresh(2)).unwrap();
    assert_eq!(tag.kind, RefKind::Tag);
    assert_eq!(files_of(&refs, &tag), ["a", "b", "c"]);
    // The source goes; the clones keep every file.
    refs.delete(&src).unwrap();
    assert_eq!(files_of(&refs, &branch), ["a", "b", "c"]);
    assert_eq!(files_of(&refs, &tag), ["a", "b", "c"]);
    // A clone of a branch name that is taken is refused. A tag name of the
    // same tree gives the existing tag (D-6 of Phase 49).
    assert!(matches!(refs.clone_ref(&branch, RefKind::Branch, Some("copy"), fresh(3)), Err(RefError::NameTaken(_))));
    assert_eq!(refs.clone_ref(&branch, RefKind::Tag, Some("v1"), fresh(4)).unwrap().id, tag.id);
}

#[test]
fn a_pin_of_an_older_commit_of_another_branch_reads_back_whole() {
    let _dog = watchdog("a_pin_of_an_older_commit_of_another_branch_reads_back_whole", DOG);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b", "c"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    // Walk the log of the branch to the commit that had one file.
    let mut commits = Vec::new();
    refs.log(&src, &mut |item| {
        if let LogItem::Commit(key, c) = item {
            commits.push((key, c));
        }
        Ok(true)
    })
    .unwrap();
    assert_eq!(commits.len(), 3, "three commits, newest first");
    let (old, _) = commits[2];
    let pin = refs.pin(old, &src, Some("old"), Some(2_000_000_000), fresh(1)).unwrap();
    assert_eq!(pin.kind, RefKind::Pin);
    assert_eq!(pin.engine_name, format!("pin/{}", pin.id));
    assert_eq!((pin.props.expires, pin.props.parent), (Some(2_000_000_000), Some(src.id)));
    assert_eq!(files_of(&refs, &pin), ["a"]);
    // The head of the source pins too, and a key that is no commit does not.
    let head = refs.pin(src.commit_key(), &src, None, None, fresh(2)).unwrap();
    assert_eq!(files_of(&refs, &head), ["a", "b", "c"]);
    assert!(refs.pin(slicefs_traits::key::ObjectKey::example(99), &src, None, None, fresh(3)).is_err());
    // A tag of an older commit.
    let tag = refs.tag(Some("old-tag"), old, &src, fresh(4)).unwrap();
    assert_eq!(tag.engine_name, "old-tag");
    // A stop of the log walk.
    let mut seen = 0;
    refs.log(&src, &mut |_| {
        seen += 1;
        Ok(false)
    })
    .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(files_of(&refs, &tag), ["a"]);
    // Delete the pin.
    refs.delete(&pin).unwrap();
    assert!(refs.list(&[RefKind::Pin]).unwrap().iter().all(|p| p.id != pin.id));
}

#[test]
fn a_log_ends_at_the_first_commit_and_a_damaged_note_does_not_stop_the_list() {
    let _dog = watchdog("a_log_ends_at_the_first_commit_and_a_damaged_note_does_not_stop_the_list", DOG);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let mut n = 0;
    refs.log(&src, &mut |_| {
        n += 1;
        Ok(true)
    })
    .unwrap();
    assert_eq!(n, 1);
    // A branch whose note does not read: listed, and marked.
    let (io, log) = StoreIo::open_on_with(dir.path(), "odd", SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(io)));
    meta.attach_refs(RefsInit { node_id: NODE, head: None, note: vec![1, 2, 3] });
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    meta.commit().unwrap();
    meta.shutdown_wal().unwrap();
    drop(meta);
    cs.close().unwrap();
    let all = refs.list_all().unwrap();
    assert_eq!(all.len(), 2);
    let odd = all.iter().find(|r| r.engine_name == "odd").unwrap();
    assert!(odd.damaged.is_some(), "the bad note is reported");
    assert_eq!(odd.name(), Some("odd"));
    assert!(all.iter().find(|r| r.engine_name == "src").unwrap().damaged.is_none());
}

/// A ref change is durable at the swap of its engine record: a second handle of
/// the store sees a branch that was made and a pin that was deleted at once, with
/// no journal to replay.
#[test]
fn a_ref_change_is_durable_at_the_name_swap() {
    let _dog = watchdog("a_ref_change_is_durable_at_the_name_swap", DOG);
    let dir = TempDir::new().unwrap();
    let writer = map(dir.path());
    let reader = map(dir.path());
    source(dir.path(), "src", &["a"]);
    let src = writer.resolve("src", |_| true).unwrap();
    assert_eq!(src.id, reader.resolve("src", |_| true).unwrap().id);
    let made = writer.create_branch(Some("fresh"), BTreeMap::new(), None, fresh(1)).unwrap();
    let pin = writer.pin(src.commit_key(), &src, None, None, fresh(2)).unwrap();
    // Another handle, opened before the changes, lists them with no replay.
    let ids: Vec<RefId> = reader.list_all().unwrap().into_iter().map(|r| r.id).collect();
    assert!(ids.contains(&made.id) && ids.contains(&pin.id), "{ids:?}");
    writer.delete(&pin).unwrap();
    let ids: Vec<RefId> = reader.list_all().unwrap().into_iter().map(|r| r.id).collect();
    assert!(ids.contains(&made.id) && !ids.contains(&pin.id), "{ids:?}");
    // The records are in the shared store: a third handle made after the
    // process of the first would see the same.
    assert_eq!(map(dir.path()).list_all().unwrap().len(), ids.len());
}

/// A copier makes the refs of another store with their names and notes as they
/// are, on the packs of a holder branch; a name that is there is not changed.
#[test]
fn a_copier_makes_a_ref_once_and_reports_a_name_that_differs() {
    let _dog = watchdog("a_copier_makes_a_ref_once_and_reports_a_name_that_differs", DOG);
    let (a, b) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let from = map(a.path());
    let user = BTreeMap::from([("owner".to_owned(), "ann".to_owned())]);
    let side = from.create_branch(Some("side"), user, Some(4_000_000_000), fresh(1)).unwrap();
    let temp = from.create_temp(None, fresh(2)).unwrap();

    source(b.path(), "holder", &["a", "b"]);
    let to = map(b.path());
    let holder = to.resolve("holder", |_| true).unwrap();
    let copier = to.copier("holder").unwrap();
    // A temporary branch is copied too (rehash loses no data), with its kind.
    assert_eq!(copier.copy(&temp, holder.commit_key()).unwrap(), Copied::Made);
    let made = to.resolve(&temp.id.to_string(), |_| true).unwrap();
    assert_eq!((made.kind, made.id), (RefKind::Temp, temp.id));
    assert_eq!(copier.copy(&side, holder.commit_key()).unwrap(), Copied::Made);
    assert_eq!(copier.copy(&side, holder.commit_key()).unwrap(), Copied::Same);
    // The same name with other properties, or on another commit, is not changed.
    let mut other = side.clone();
    other.head.note[1] ^= 1;
    assert_eq!(copier.copy(&other, holder.commit_key()).unwrap(), Copied::Differs);
    let mut head_key = holder.commit_key();
    head_key.0[0] ^= 1;
    assert_eq!(copier.copy(&side, head_key).unwrap(), Copied::Differs);
    // A commit that the holder does not have is an error, and no ref is made.
    let mut tag = side.clone();
    (tag.kind, tag.engine_name) = (RefKind::Tag, "v1".to_owned());
    assert!(copier.copy(&tag, head_key).is_err());
    copier.close().unwrap();

    let copied = to.resolve("side", |k| k == RefKind::Branch).unwrap();
    assert_eq!((copied.id, &copied.props, copied.engine_name.as_str()), (side.id, &side.props, "side"));
    assert_eq!(copied.commit_key(), holder.commit_key());
    assert_eq!(files_of(&to, &copied), ["a", "b"]);
    assert!(to.resolve("v1", |_| true).is_err(), "the failed copy made no ref");
}

/// Packs whose remove waits until the test lets it go: the collector of the
/// test stops after its last read of the roots and the leases, and after its
/// doomed list is out, right before it deletes the packs.
struct HeldRemove {
    inner: Arc<storage::SharedDir>,
    removing: Mutex<std::sync::mpsc::Sender<()>>,
    go: Mutex<std::sync::mpsc::Receiver<()>>,
}

/// No wait of these tests is longer than this.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(60);

impl storage::SharedPacks for HeldRemove {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
        storage::SharedPacks::write(&*self.inner, name, data)
    }
    fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::read(&*self.inner, name, off, buf)
    }
    fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
        if !names.is_empty() {
            let _ = self.removing.lock().unwrap().send(());
            self.go.lock().unwrap().recv_timeout(LIMIT).expect("the test lets the remove go");
        }
        storage::SharedPacks::remove(&*self.inner, names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::each(&*self.inner, f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        storage::SharedPacks::snap_write(&*self.inner, name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::snap_read(&*self.inner, name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::snap_each(&*self.inner, f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        storage::SharedPacks::snap_remove(&*self.inner, names)
    }
}

/// WR-03 of the Phase 41 review: a pin or a tag of an older commit of a
/// history (not the head) is made while a collector round has doomed the packs
/// that only that commit uses, before the collector deletes them. The new ref
/// must never name objects that are gone: the ref is refused, or it is whole
/// after the round.
#[test]
fn a_pin_of_an_older_commit_never_names_what_a_round_deletes() {
    let _dog = watchdog("a_pin_of_an_older_commit_never_names_what_a_round_deletes", DOG);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b", "c"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let mut commits = Vec::new();
    refs.log(&src, &mut |item| {
        if let LogItem::Commit(key, _) = item {
            commits.push(key);
        }
        Ok(true)
    })
    .unwrap();
    let old = commits[2];

    // A collector round that stops right before its delete.
    let (removing_tx, removing) = std::sync::mpsc::channel();
    let (go, go_rx) = std::sync::mpsc::channel();
    let shared = storage::SharedDir::shared_with(dir.path(), SYNC).unwrap();
    let held = Arc::new(HeldRemove { inner: Arc::clone(&shared), removing: Mutex::new(removing_tx), go: Mutex::new(go_rx) });
    let opts = metadata::refs::options();
    let es = ChunkStore::prepare(storage_engine::Store::new(held, shared, dir.path().join("local").join("gc-scratch")), &opts).unwrap();
    // The round runs on its own thread: it returns the disk syncs of that
    // thread, which the guard of the test does not see.
    let round = std::thread::spawn(move || {
        let done = storage_engine::collect(&es, &metadata::refs::SliceRefs, &storage_engine::CollectOptions::default());
        (done, storage::syncs_on_this_thread())
    });
    removing.recv_timeout(LIMIT).expect("the round dooms the packs of the old commit");

    let pin = refs.pin(old, &src, Some("old"), None, fresh(1));
    let tag = refs.tag(Some("old-tag"), old, &src, fresh(2));
    go.send(()).unwrap();
    let (done, syncs) = round.join().unwrap();
    let done = done.unwrap();
    assert_eq!(syncs, 0, "the round made {syncs} disk syncs on its thread: its real time follows the disk (#907)");
    assert!(done.packs >= 1, "the round deleted packs: {done:?}");
    for made in [pin, tag] {
        match made {
            Ok(r) => assert_eq!(files_of(&refs, &r), ["a"], "{} names objects that the round deleted", r.engine_name),
            Err(e) => assert!(e.to_string().contains("not whole"), "{e}"),
        }
    }
}

/// A store that moves a virtual clock on each pack read (while `armed`), and
/// writes down the time of each swap of a lease record. The walk of a pin then
/// takes time that the test controls, with no sleep.
struct Timed {
    inner: Arc<storage::SharedDir>,
    clock: Arc<storage_engine::conformance::VirtualClock>,
    step: std::time::Duration,
    armed: std::sync::atomic::AtomicBool,
    reads: std::sync::atomic::AtomicUsize,
    swaps: Mutex<Vec<(String, std::time::Duration)>>,
}

impl storage::SharedPacks for Timed {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
        storage::SharedPacks::write(&*self.inner, name, data)
    }
    fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.armed.load(std::sync::atomic::Ordering::SeqCst) {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            storage_engine::Clock::sleep(&*self.clock, self.step);
        }
        storage::SharedPacks::read(&*self.inner, name, off, buf)
    }
    fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
        storage::SharedPacks::remove(&*self.inner, names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::each(&*self.inner, f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        storage::SharedPacks::snap_write(&*self.inner, name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::snap_read(&*self.inner, name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::snap_each(&*self.inner, f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        storage::SharedPacks::snap_remove(&*self.inner, names)
    }
}

impl storage::Values for Timed {
    fn get(&self, space: storage::Space, key: &str) -> storage::Result<Option<(Vec<u8>, storage::Version)>> {
        self.inner.get(space, key)
    }
    fn swap(&self, space: storage::Space, key: &str, expected: Option<&storage::Version>, new: &[u8]) -> storage::Result<storage::Version> {
        let done = self.inner.swap(space, key, expected, new);
        if space == storage::Space::Lease && self.armed.load(std::sync::atomic::Ordering::SeqCst) {
            self.swaps.lock().unwrap().push((key.to_owned(), storage_engine::Clock::now(&*self.clock)));
        }
        done
    }
    fn remove(&self, space: storage::Space, key: &str) -> storage::Result<()> {
        self.inner.remove(space, key)
    }
    fn remove_if(&self, space: storage::Space, key: &str, version: &storage::Version) -> storage::Result<()> {
        self.inner.remove_if(space, key, version)
    }
    fn list(&self, space: storage::Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.inner.list(space, prefix, after, limit)
    }
}

/// The walk of a pin of an older commit (WR-03 of the Phase 41 review) takes a
/// long time: each read of a pack takes 0.6 of `renew` on the virtual clock.
/// The writer of the new ref must change its lease record at least once in
/// each watch of `renew + poll`, the proof that a watcher uses to judge a
/// writer dead (row 2). So the walk renews after half of `renew`, as the renew
/// loop of a mount does (`Tuning::renew_every`), not after the full `renew`.
#[test]
fn a_long_pin_walk_renews_the_lease_in_the_watch() {
    let _dog = watchdog("a_long_pin_walk_renews_the_lease_in_the_watch", DOG);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b", "c"]);
    let clock = Arc::new(storage_engine::conformance::VirtualClock::default());
    let shared = storage::SharedDir::shared_with(dir.path(), SYNC).unwrap();
    let mut tuning = storage_engine::Tuning::default();
    let step = tuning.renew.mul_f64(0.6);
    let timed = Arc::new(Timed {
        inner: shared,
        clock: Arc::clone(&clock),
        step,
        armed: false.into(),
        reads: 0.into(),
        swaps: Mutex::new(Vec::new()),
    });
    let mut engine = storage_engine::Store::new(timed.clone(), timed.clone(), dir.path().join("local").join("gc-scratch"));
    engine.clock = clock.clone();
    tuning = engine.t.clone();
    let opts = metadata::refs::options();
    let store = ChunkStore::prepare(engine, &opts).unwrap();
    let refs = RefMap::new(store, opts, dir.path().to_path_buf(), NODE, None);
    let src = refs.resolve("src", |_| true).unwrap();
    let mut commits = Vec::new();
    refs.log(&src, &mut |item| {
        if let LogItem::Commit(key, _) = item {
            commits.push(key);
        }
        Ok(true)
    })
    .unwrap();

    timed.armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let pin = refs.pin(commits[2], &src, Some("old"), None, fresh(1));
    timed.armed.store(false, std::sync::atomic::Ordering::SeqCst);
    let end = storage_engine::Clock::now(&*clock);
    pin.expect("the pin is made");
    let swaps = timed.swaps.lock().unwrap().clone();
    // The writer of the new ref is the last one that opened. Its record changes
    // at its open, at each renewal of the walk, and at its end.
    let writer = &swaps.last().expect("the writer changed its lease record").0;
    let times: Vec<std::time::Duration> = swaps.iter().filter(|(k, _)| k == writer).map(|(_, t)| *t).collect();
    let reads = timed.reads.load(std::sync::atomic::Ordering::SeqCst);
    assert!(reads >= 6, "the walk is long enough to need renewals: {reads} reads");
    // The walk reads a few packs before its first pin, and the test moves the
    // clock on each read, so the first gap after the open is not the rule here.
    // From the first renewal on, the record changes in each watch.
    let renewals: Vec<_> = times.iter().copied().filter(|t| *t > times[0] && *t < end).collect();
    assert!(renewals.len() >= 3, "the walk renewed the lease while it ran: {times:?}");
    let watch = tuning.renew + tuning.poll;
    for pair in renewals.windows(2) {
        let gap = pair[1] - pair[0];
        assert!(gap < watch, "the lease record did not change for {gap:?} (the watch is {watch:?}): {times:?}");
    }
}
