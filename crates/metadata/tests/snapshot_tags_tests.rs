//! A tag gets a snapshot metadata object, also a tag made by a clone (#525);
//! a pin and a branch clone do not (OBJ-02, D-16). `slicefs root commit
//! --snapshot` makes its tag through `RefMap::tag`, so these tests cover it
//! too. A second tag of a name is a success only for the same tree (D-6).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use chunk_store::ChunkStore;
use metadata::commit::read_head;
use metadata::names::{Fresh, LogItem, Props, RefError, RefId, RefInfo, RefKind, RefMap, TagLook};
use metadata::refs::SliceRefs;
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{WalConfig, create_wal};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::{FileSync, Listed, PackName, SharedPacks, SnapName};
use storage_engine::{CollectOptions, ManualClock, collect};
use tempfile::TempDir;

const NODE: [u8; 16] = [7; 16];
const LIMIT: Duration = Duration::from_secs(120);

/// The sync of every store and journal of these tests: none (see [`Guard`]).
/// Every opener of a test folder uses it: a handle of another sync replaces
/// the shared handle of the folder.
const SYNC: FileSync = FileSync::Skip;

/// The guard of one test: a real-time watchdog, and the check that the test
/// made no disk sync (#907).
///
/// The watchdog aborts the process when the guard is not dropped after
/// `limit`, so a hang fails CI and does not block it.
///
/// At its drop (the end of the test, after the drop of the stores) the guard
/// checks that the thread of the test made no disk sync. The stores are in
/// temporary folders and no test crashes the system, so they use
/// `FileSync::Skip` ([`SYNC`]). With full syncs each test made 45 to 127
/// disk syncs, and the real time of this file followed the disk: under disk
/// load all 13 tests ran for more than 60 s at the same time, and the
/// watchdog stopped the process (#907, as #463 and #728). Most syncs of a
/// test run on its own thread, and the upload threads use the same folder
/// handle, so a store or a journal that syncs again shows here.
struct Guard {
    _dog: mpsc::Sender<()>,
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

fn watchdog(name: &'static str, limit: Duration) -> Guard {
    let syncs = storage::syncs_on_this_thread();
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: watchdog: the real-time bound of a test that hangs
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    Guard { _dog: tx, syncs }
}

/// The engine store of the folder `dir`, with the sync of these tests.
fn dir_store(dir: &std::path::Path) -> storage_engine::Store {
    chunk_store::engine::dir_store_with(dir, SYNC).unwrap()
}

fn map(dir: &std::path::Path) -> RefMap {
    let opts = metadata::refs::options();
    let store = ChunkStore::prepare(dir_store(dir), &opts).unwrap();
    RefMap::new(store, opts, dir.to_path_buf(), NODE, None)
}

fn fresh(n: u8) -> Fresh {
    Fresh { ms: 1_700_000_000_000 + u64::from(n) * 1000, rand: [n; 10] }
}

/// A branch `name` with one commit after each file of `files`.
fn source(dir: &std::path::Path, name: &str, files: &[&str]) {
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [9; 10]), RefKind::Branch, 1_700_000_000);
    props.name = Some(name.to_owned());
    let (io, log) = StoreIo::open_on_with(dir, name, SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let mut meta = DictMetadataStore::new(Arc::new(Mutex::new(io)));
    meta.attach_refs(RefsInit { node_id: NODE, head: None, note: props.encode().unwrap() });
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    for f in files {
        let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        meta.link(1, f, ino).unwrap();
        meta.commit().unwrap();
    }
    meta.shutdown_wal().unwrap();
    drop(meta);
    cs.close().unwrap();
}

/// A branch `name` with one commit object of the tree `tree`: another commit
/// of a tree that a commit of another branch has.
fn same_tree_branch(dir: &std::path::Path, name: &str, tree: ObjectKey) {
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [8; 10]), RefKind::Branch, 1_700_000_000);
    props.name = Some(name.to_owned());
    let (mut io, _log) = StoreIo::open_on_with(dir, name, SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let c = metadata::commit::Commit { tree, parents: Vec::new(), time: 1_700_000_001, node: NODE, message: Some("the same tree".into()), view: None };
    let key = metadata::commit::write_commit(&mut io, &c);
    io.sync_written().unwrap();
    cs.commit_plain(chunk_store::ObjectId(key.0), metadata::kinds::K_COMMIT, &props.encode().unwrap()).unwrap();
    cs.close().unwrap();
}

/// The names in the root directory of the tree that `info` names.
fn files_of(refs: &RefMap, info: &RefInfo) -> Vec<String> {
    let cs = refs.open_front(info).unwrap();
    let head = read_head(&cs, &info.head).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&cs))));
    let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let mut names: Vec<String> = meta.list_directory(1).unwrap().into_iter().map(|e| e.name).filter(|n| n != "." && n != "..").collect();
    names.sort();
    let _ = cs.close();
    names
}

/// The commits of a branch, newest first.
fn commits(refs: &RefMap, src: &RefInfo) -> Vec<ObjectKey> {
    let mut out = Vec::new();
    refs.log(src, &mut |item| {
        if let LogItem::Commit(key, _) = item {
            out.push(key);
        }
        Ok(true)
    })
    .unwrap();
    out
}

/// The snapshot objects of the store: the objects of the snap/ key space
/// with role 0 (the pack-list object of a commit has role 1 or 2, D-10).
fn snaps(refs: &RefMap) -> Vec<SnapName> {
    let store = refs.store();
    let mut out = Vec::new();
    store
        .packs
        .snap_each(&mut |n| {
            out.push(n);
            Ok(())
        })
        .unwrap();
    let role = |name: SnapName| {
        let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
            store.packs.snap_read(name, off, buf)?;
            Ok(())
        };
        storage_engine::snapshot::SnapshotReader::open(read, name.len, store.hasher).unwrap().role()
    };
    out.retain(|n| role(*n) == storage_engine::snapshot::ROLE_SNAP);
    out.sort();
    out
}

/// D-16: a tag of the head (a bare writer adopts the held commit) and a tag
/// of an older commit (a writer pins its closure) each get one snapshot
/// object, and read back whole.
#[test]
fn a_tag_has_a_snapshot_object() {
    let _dog = watchdog("a_tag_has_a_snapshot_object", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b", "c"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let old = commits(&refs, &src)[2];

    let head = refs.tag(Some("at-head"), src.commit_key(), &src, fresh(1)).unwrap();
    let older = refs.tag(Some("at-older"), old, &src, fresh(2)).unwrap();
    let store = refs.store();
    let mut want = Vec::new();
    for (info, files) in [(&head, vec!["a", "b", "c"]), (&older, vec!["a"])] {
        let c = store.tag(&info.engine_name).unwrap();
        let snap = c.snap.unwrap_or_else(|| panic!("the tag {} has a snapshot object", info.engine_name));
        want.push(snap);
        assert_eq!(files_of(&refs, info), files);
    }
    want.sort();
    assert_eq!(snaps(&refs), want, "one object for each tag");
}

/// D-16: a pin (of the head and of an older commit) gets no snapshot object.
#[test]
fn a_pin_has_no_snapshot_object() {
    let _dog = watchdog("a_pin_has_no_snapshot_object", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let old = commits(&refs, &src)[1];

    let pins = [
        refs.pin(src.commit_key(), &src, None, None, fresh(1)).unwrap(),
        refs.pin(old, &src, None, None, fresh(2)).unwrap(),
    ];
    let store = refs.store();
    for p in &pins {
        assert_eq!(store.tag(&p.engine_name).unwrap().snap, None, "{}", p.engine_name);
    }
    assert_eq!(files_of(&refs, &pins[1]), ["a"]);
    assert!(snaps(&refs).is_empty(), "no snapshot object");
}

/// The packs of a directory store, with a count of the reads of pack tables
/// (a read that ends at the end of a pack) and of snapshot objects.
struct Counting {
    inner: Arc<dyn SharedPacks>,
    tables: AtomicUsize,
    snap_reads: AtomicUsize,
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.inner.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if off + buf.len() as u64 >= name.len {
            self.tables.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.inner.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.snap_reads.fetch_add(1, Ordering::SeqCst);
        self.inner.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.inner.snap_remove(names)
    }
}

/// A map of refs on the packs of `dir`, through a counter.
fn counting_map(dir: &std::path::Path) -> (RefMap, Arc<Counting>) {
    let opts = metadata::refs::options();
    let mut store = ChunkStore::prepare(dir_store(dir), &opts).unwrap();
    let c = Arc::new(Counting { inner: store.packs.clone(), tables: AtomicUsize::new(0), snap_reads: AtomicUsize::new(0) });
    store.packs = c.clone();
    (RefMap::new(store, opts, dir.to_path_buf(), NODE, None), c)
}

/// #525: a tag made by a clone is a tag, so it gets a snapshot object, and a
/// reader of the tag reads its tree from the object and reads no pack table.
#[test]
fn a_clone_tag_has_a_snapshot_object() {
    let _dog = watchdog("a_clone_tag_has_a_snapshot_object", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let (refs, c) = counting_map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();

    let tag = refs.clone_ref(&src, RefKind::Tag, Some("copy-tag"), fresh(3)).unwrap();
    let commit = refs.store().tag(&tag.engine_name).unwrap();
    let snap = commit.snap.expect("the clone tag has a snapshot object");
    assert_eq!(snaps(&refs), vec![snap], "one object, of the clone tag");
    assert_eq!(tag.commit_key(), src.commit_key(), "the tag names the head of the source");

    c.tables.store(0, Ordering::SeqCst);
    c.snap_reads.store(0, Ordering::SeqCst);
    assert_eq!(files_of(&refs, &tag), ["a", "b"]);
    let (tables, snap_reads) = (c.tables.load(Ordering::SeqCst), c.snap_reads.load(Ordering::SeqCst));
    eprintln!("reads: {tables} of pack tables, {snap_reads} of the snapshot object");
    assert_eq!(tables, 0, "a reader of the clone tag reads no pack table");
    assert!(snap_reads >= 1, "the reader read the snapshot object");
}

/// #525: a clone of kind branch stays plain: its head has no snapshot object.
#[test]
fn a_clone_branch_stays_plain() {
    let _dog = watchdog("a_clone_branch_stays_plain", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();

    let branch = refs.clone_ref(&src, RefKind::Branch, Some("copy"), fresh(4)).unwrap();
    assert_eq!(refs.store().branch(&branch.engine_name).unwrap().snap, None);
    assert_eq!(files_of(&refs, &branch), ["a", "b"]);
    assert!(snaps(&refs).is_empty(), "no snapshot object");
}

/// The tree of the commit object `commit`, read through a hold of `info`.
fn tree_of(refs: &RefMap, info: &RefInfo, commit: ObjectKey) -> ObjectKey {
    let cs = refs.open_front(info).unwrap();
    let bytes = metadata::store_io::get_object(&cs, &commit).unwrap();
    let _ = cs.close();
    metadata::commit::Commit::decode(&bytes).unwrap().tree
}

/// D-6: a second tag of a name that a tag of the same tree has is a success.
/// It gives the existing tag, and nothing new is made: the same commit again
/// (a retry), and another commit object of the same tree (the head of another
/// branch).
#[test]
fn same_name_same_tree_is_a_success() {
    let _dog = watchdog("same_name_same_tree_is_a_success", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let tree = {
        let refs = map(dir.path());
        let src = refs.resolve("src", |_| true).unwrap();
        tree_of(&refs, &src, src.commit_key())
    };
    same_tree_branch(dir.path(), "src2", tree);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let src2 = refs.resolve("src2", |_| true).unwrap();
    assert_ne!(src.commit_key(), src2.commit_key(), "two commit objects");
    assert_eq!(tree_of(&refs, &src, src.commit_key()), tree_of(&refs, &src2, src2.commit_key()), "of the same tree");

    let first = refs.tag(Some("n"), src.commit_key(), &src, fresh(1)).unwrap();
    let made = snaps(&refs);
    assert_eq!(made.len(), 1);
    let again = refs.tag(Some("n"), src.commit_key(), &src, fresh(2)).unwrap();
    assert_eq!(again.id, first.id, "the same commit again gives the existing tag");
    assert_ne!(again.id, fresh(2).id());
    let other = refs.tag(Some("n"), src2.commit_key(), &src2, fresh(3)).unwrap();
    assert_eq!(other.id, first.id, "another commit of the same tree gives the existing tag");
    assert_eq!(other.commit_key(), src.commit_key(), "the tag still names its first commit");
    let clone = refs.clone_ref(&src2, RefKind::Tag, Some("n"), fresh(4)).unwrap();
    assert_eq!(clone.id, first.id, "a clone tag of the same tree gives the existing tag");
    assert_eq!(snaps(&refs), made, "nothing new is made");
    assert_eq!(refs.same_tree_tag("n", &tree_of(&refs, &src, src.commit_key())).unwrap().map(|i| i.id), Some(first.id));
}

/// D-6: a second tag of a name at a commit of another tree is `NameTaken`,
/// and nothing is made.
#[test]
fn same_name_other_tree_is_taken() {
    let _dog = watchdog("same_name_other_tree_is_taken", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    source(dir.path(), "other", &["x"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let other = refs.resolve("other", |_| true).unwrap();
    let old = commits(&refs, &src)[1];

    refs.tag(Some("n"), src.commit_key(), &src, fresh(1)).unwrap();
    let made = snaps(&refs);
    let e = refs.tag(Some("n"), old, &src, fresh(2)).unwrap_err();
    assert!(matches!(&e, RefError::NameTaken(n) if n == "n"), "{e}");
    let e = refs.clone_ref(&other, RefKind::Tag, Some("n"), fresh(3)).unwrap_err();
    assert!(matches!(&e, RefError::NameTaken(n) if n == "n"), "a clone tag of another tree: {e}");
    assert_eq!(snaps(&refs), made, "nothing is made");
    assert!(refs.same_tree_tag("n", &tree_of(&refs, &src, old)).unwrap().is_none());
}

/// D-6: the name of a deleted tag stays taken, also for the same tree, until
/// the grace time of the collector ends (on a `ManualClock`). Then it is free.
#[test]
fn a_deleted_name_stays_taken_in_its_grace_time() {
    let _dog = watchdog("a_deleted_name_stays_taken_in_its_grace_time", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let opts = metadata::refs::options();
    let mut store = ChunkStore::prepare(dir_store(dir.path()), &opts).unwrap();
    let clock = ManualClock::new();
    store.clock = clock.clone();
    let refs = RefMap::new(store, opts, dir.path().to_path_buf(), NODE, None);
    let src = refs.resolve("src", |_| true).unwrap();
    let old = commits(&refs, &src)[1];

    let first = refs.tag(Some("n"), src.commit_key(), &src, fresh(1)).unwrap();
    refs.delete(&first).unwrap();
    let grace = Duration::from_secs(24 * 60 * 60);
    let gc = CollectOptions { tombstone_grace: grace, ..CollectOptions::default() };
    let round = || clock.drive(Duration::from_secs(1), Duration::from_secs(3600), || collect(refs.store(), &SliceRefs, &gc).unwrap());
    for commit in [src.commit_key(), old] {
        let e = refs.tag(Some("n"), commit, &src, fresh(2)).unwrap_err();
        assert!(matches!(&e, RefError::NameTaken(_)), "{e}");
    }
    assert_eq!(round().tombstones, 0);
    clock.advance(grace / 2);
    assert_eq!(round().tombstones, 0, "in the grace time");
    let e = refs.tag(Some("n"), src.commit_key(), &src, fresh(3)).unwrap_err();
    assert!(matches!(&e, RefError::NameTaken(_)), "{e}");
    assert!(matches!(refs.look_tag("n").unwrap(), TagLook::Taken), "#623: the tombstone holds the name");
    clock.advance(grace);
    assert_eq!(round().tombstones, 1, "after the grace time");
    assert!(matches!(refs.look_tag("n").unwrap(), TagLook::Free), "the collector freed the name");
    // The rounds took the older commit (a parent is a weak link): tag the head.
    let again = refs.tag(Some("n"), src.commit_key(), &src, fresh(4)).unwrap();
    assert_eq!(again.id, fresh(4).id(), "a new tag of the free name");
}

/// The tree of the head of the branch `name`.
fn head_tree(refs: &RefMap, name: &str) -> ObjectKey {
    let src = refs.resolve(name, |_| true).unwrap();
    tree_of(refs, &src, src.commit_key())
}

/// #623: a name with no record in the tag space is free, and `taken_tag`
/// (through `same_tree_tag` and `tag`) agrees: a new tag of the name is made.
#[test]
fn look_tag_of_a_name_with_no_record_is_free() {
    let _dog = watchdog("look_tag_of_a_name_with_no_record_is_free", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a"]);
    let refs = map(dir.path());
    let tree = head_tree(&refs, "src");
    assert!(matches!(refs.look_tag("n").unwrap(), TagLook::Free));
    assert!(refs.same_tree_tag("n", &tree).unwrap().is_none());
    let src = refs.resolve("src", |_| true).unwrap();
    let made = refs.tag(Some("n"), src.commit_key(), &src, fresh(1)).unwrap();
    assert_eq!(made.id, fresh(1).id(), "a free name gives a new tag");
}

/// #623: a live tag gives its ref and its decoded commit object: the tree it
/// was made from, and no view. `taken_tag` agrees: the same tree gives the
/// tag, another tree is `NameTaken`.
#[test]
fn look_tag_of_a_live_tag_gives_its_commit() {
    let _dog = watchdog("look_tag_of_a_live_tag_gives_its_commit", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let tree = head_tree(&refs, "src");
    let made = refs.tag(Some("n"), src.commit_key(), &src, fresh(1)).unwrap();

    let TagLook::Tag(info, commit) = refs.look_tag("n").unwrap() else {
        panic!("a live tag");
    };
    assert_eq!(info.props.name.as_deref(), Some("n"));
    assert_eq!(info.id, made.id);
    assert_eq!(info.commit_key(), src.commit_key());
    assert_eq!(commit.tree, tree, "the tree the tag was made from");
    assert!(commit.view.is_none());

    assert_eq!(refs.same_tree_tag("n", &tree).unwrap().map(|i| i.id), Some(made.id));
    let old = commits(&refs, &src)[1];
    let e = refs.tag(Some("n"), old, &src, fresh(2)).unwrap_err();
    assert!(matches!(&e, RefError::NameTaken(n) if n == "n"), "{e}");
}

/// #623: a `pin/` name is taken, and `taken_tag` agrees.
#[test]
fn look_tag_of_a_pin_is_taken() {
    let _dog = watchdog("look_tag_of_a_pin_is_taken", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let tree = head_tree(&refs, "src");
    let pin = refs.pin(src.commit_key(), &src, None, None, fresh(1)).unwrap();
    assert!(pin.engine_name.starts_with("pin/"), "{}", pin.engine_name);
    assert!(matches!(refs.look_tag(&pin.engine_name).unwrap(), TagLook::Taken));
    assert!(refs.same_tree_tag(&pin.engine_name, &tree).unwrap().is_none());
}

/// #623: a tag whose note does not read, or whose note names another kind,
/// is damage of the store, not a taken name: `look_tag`, `same_tree_tag` and
/// `tag` give a `Failed` error that names the tag, and nothing is made.
#[test]
fn look_tag_of_a_tag_whose_note_does_not_read_is_an_error() {
    let _dog = watchdog("look_tag_of_a_tag_whose_note_does_not_read_is_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let tree = head_tree(&refs, "src");
    let w = storage_engine::Writer::open(refs.store()).unwrap();
    // A good root with a note that does not read.
    w.publish("bad-note", chunk_store::ObjectId(src.commit_key().0), metadata::kinds::K_COMMIT, b"").unwrap();
    // A good root with a note of a branch.
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [6; 10]), RefKind::Branch, 1_700_000_000);
    props.name = Some("bad-kind".into());
    w.publish("bad-kind", chunk_store::ObjectId(src.commit_key().0), metadata::kinds::K_COMMIT, &props.encode().unwrap()).unwrap();
    w.close().unwrap();

    for name in ["bad-note", "bad-kind"] {
        let failed = |e: RefError| matches!(&e, RefError::Failed(t) if t.contains(&format!("the tag {name}: its note does not read"))) || panic!("{name}: {e}");
        assert!(failed(refs.look_tag(name).unwrap_err()));
        assert!(failed(refs.same_tree_tag(name, &tree).unwrap_err()));
        assert!(failed(refs.tag(Some(name), src.commit_key(), &src, fresh(2)).unwrap_err()));
    }
}

/// #623: a tag whose commit object is no commit is damage of the store, not
/// a taken name: `look_tag`, `same_tree_tag` and `tag` give a `Failed` error
/// that names the tag, and nothing is made. (A tag of a root that the store
/// does not have cannot be made here: the engine refuses that publish.)
#[test]
fn look_tag_of_a_tag_whose_commit_does_not_read_is_an_error() {
    let _dog = watchdog("look_tag_of_a_tag_whose_commit_does_not_read_is_an_error", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let tree = head_tree(&refs, "src");
    let w = storage_engine::Writer::open(refs.store()).unwrap();
    // A good note with a root that is no commit object.
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [5; 10]), RefKind::Tag, 1_700_000_000);
    props.name = Some("bad-root".into());
    let junk = w.put(b"no commit object").unwrap();
    w.publish("bad-root", junk, 0, &props.encode().unwrap()).unwrap();
    w.close().unwrap();

    let failed = |e: RefError| matches!(&e, RefError::Failed(t) if t.contains("the tag bad-root")) || panic!("{e}");
    assert!(failed(refs.look_tag("bad-root").unwrap_err()));
    assert!(failed(refs.same_tree_tag("bad-root", &tree).unwrap_err()));
    assert!(failed(refs.tag(Some("bad-root"), src.commit_key(), &src, fresh(2)).unwrap_err()));
}

/// #623: `oldest_tag_of_tree` gives the live tag of the lowest ID whose
/// commit has the tree, passes over a branch and a tag of another tree, and
/// gives `None` for a tree that no tag has.
#[test]
fn oldest_tag_of_tree_gives_the_oldest_live_tag() {
    let _dog = watchdog("oldest_tag_of_tree_gives_the_oldest_live_tag", LIMIT);
    let dir = TempDir::new().unwrap();
    source(dir.path(), "src", &["a", "b"]);
    let refs = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    let tree = head_tree(&refs, "src");
    assert!(refs.oldest_tag_of_tree(&tree).unwrap().is_none(), "a branch is no tag");
    let old = commits(&refs, &src)[1];
    refs.tag(Some("other"), old, &src, fresh(1)).unwrap();
    let second = refs.tag(Some("second"), src.commit_key(), &src, fresh(3)).unwrap();
    let first = refs.tag(Some("first"), src.commit_key(), &src, fresh(2)).unwrap();
    assert_eq!(refs.oldest_tag_of_tree(&tree).unwrap().map(|i| i.id), Some(first.id), "the lowest ID");
    refs.delete(&first).unwrap();
    assert_eq!(refs.oldest_tag_of_tree(&tree).unwrap().map(|i| i.id), Some(second.id), "a deleted tag is passed over");
}
