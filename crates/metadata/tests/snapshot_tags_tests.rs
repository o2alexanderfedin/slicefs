//! A tag gets a snapshot metadata object, also a tag made by a clone (#525);
//! a pin and a branch clone do not (OBJ-02, D-16). `slicefs root commit
//! --snapshot` makes its tag through `RefMap::tag`, so these tests cover it
//! too.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use chunk_store::ChunkStore;
use metadata::commit::read_head;
use metadata::names::{Fresh, LogItem, Props, RefId, RefInfo, RefKind, RefMap};
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{WalConfig, create_wal};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::{Listed, PackName, SharedPacks, SnapName};
use tempfile::TempDir;

const NODE: [u8; 16] = [7; 16];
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

fn map(dir: &std::path::Path) -> RefMap {
    let opts = metadata::refs::options();
    let store = ChunkStore::prepare(chunk_store::engine::dir_store(dir).unwrap(), &opts).unwrap();
    RefMap::new(store, opts, dir.to_path_buf(), NODE, None)
}

fn fresh(n: u8) -> Fresh {
    Fresh { ms: 1_700_000_000_000 + u64::from(n) * 1000, rand: [n; 10] }
}

/// A branch `name` with one commit after each file of `files`.
fn source(dir: &std::path::Path, name: &str, files: &[&str]) {
    let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [9; 10]), RefKind::Branch, 1_700_000_000);
    props.name = Some(name.to_owned());
    let (io, log) = StoreIo::open_on(dir, name).unwrap();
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

/// The snapshot objects of the store.
fn snaps(refs: &RefMap) -> Vec<SnapName> {
    let mut out = Vec::new();
    refs.store()
        .packs
        .snap_each(&mut |n| {
            out.push(n);
            Ok(())
        })
        .unwrap();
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
    let mut store = ChunkStore::prepare(chunk_store::engine::dir_store(dir).unwrap(), &opts).unwrap();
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
