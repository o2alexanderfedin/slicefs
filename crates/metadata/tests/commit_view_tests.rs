//! The link from a commit to its tar view (D-1, D-2 of Phase 49): commit
//! object version 2 with one optional strong link, and the walkers of a
//! commit that follow it (the collector, the snapshot object of a tag, the
//! closure walk of a tag of an older commit).

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use chunk_store::file::{FileReader, FileWriter, file_objects, for_each_entry};
use chunk_store::{ChunkStore, ObjectId, Options};
use metadata::commit::{COMMIT_PREFIX, COMMIT_VERSION_VIEW, Commit, CommitError, Head, VIEW_TAR_V1, View, read_head};
use metadata::kinds::K_COMMIT;
use metadata::names::{Fresh, LogItem, Props, RefId, RefInfo, RefKind, RefMap};
use metadata::refs::SliceRefs;
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::{StoreIo, put_object, put_value, to_id};
use metadata::wal::{WalConfig, create_wal};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};
use storage::{FileSync, Listed, PackName, SharedPacks, SnapName};
use storage_engine::snapshot::SnapshotReader;
use storage_engine::{BranchLog, CollectOptions, Store, collect};
use tempfile::TempDir;

const NODE: [u8; 16] = [7; 16];
const LIMIT: Duration = Duration::from_secs(120);

/// The sync of every store and journal of these tests: none (see [`Guard`]).
/// Every opener of a test folder uses it: a handle of another sync replaces
/// the shared handle of the folder.
const SYNC: FileSync = FileSync::Skip;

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
/// thread; these tests run the collector on the test thread.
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

/// `n` bytes from `seed` that do not compress and repeat no chunk.
fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

// ── The bytes of the commit object ───────────────────────────────────────────

fn key(tag: u8, base: u8) -> ObjectKey {
    let mut b = [0u8; 33];
    b[0] = tag;
    for (i, x) in b.iter_mut().enumerate().skip(1) {
        *x = base.wrapping_add(i as u8);
    }
    ObjectKey(b)
}

/// A commit with one parent and a message: the same fields as the golden
/// bytes below.
fn sample(view: Option<View>) -> Commit {
    Commit { tree: key(0x1e, 0), parents: vec![key(0x12, 0xa0)], time: 1_765_500_000, node: [7; 16], message: Some("seed".into()), view }
}

/// The encoding of `sample(None)` by the encoder of develop before views
/// (commit 20c35fb4): a commit with no view keeps these bytes for ever.
const V1_GOLDEN: &str = "736c69636566732d636f6d6d69742d763100011e0102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f200112a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebfc060643b6900000000070707070707070707070707070707070400000073656564";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn a_commit_with_no_view_keeps_its_v1_bytes() {
    let _dog = watchdog("a_commit_with_no_view_keeps_its_v1_bytes", LIMIT);
    let bytes = sample(None).encode();
    assert_eq!(hex(&bytes), V1_GOLDEN);
    assert_eq!(Commit::decode(&bytes).unwrap(), sample(None));
}

#[test]
fn a_commit_with_a_view_round_trips() {
    let _dog = watchdog("a_commit_with_a_view_round_trips", LIMIT);
    let view = View { kind: VIEW_TAR_V1, root: key(0x1e, 0x40) };
    let c = sample(Some(view));
    let bytes = c.encode();
    assert_eq!(bytes[COMMIT_PREFIX.len()], COMMIT_VERSION_VIEW, "version 2");
    // Version 2 is the v1 fields, then the view kind and the view root.
    let v1 = sample(None).encode();
    assert_eq!(bytes.len(), v1.len() + 1 + 33);
    assert_eq!(&bytes[COMMIT_PREFIX.len() + 1..v1.len()], &v1[COMMIT_PREFIX.len() + 1..]);
    assert_eq!(bytes[v1.len()], VIEW_TAR_V1);
    assert_eq!(&bytes[v1.len() + 1..], &view.root.0);
    assert_eq!(Commit::decode(&bytes).unwrap(), c);
    // A commit with no message and a view round trips too.
    let bare = Commit { message: None, ..c.clone() };
    assert_eq!(Commit::decode(&bare.encode()).unwrap(), bare);

    // Each cut of a version 2 record is an error, and so are trailing bytes.
    for n in 0..bytes.len() {
        assert!(Commit::decode(&bytes[..n]).is_err(), "length {n}");
    }
    let mut long = bytes.clone();
    long.push(0);
    assert!(matches!(Commit::decode(&long), Err(CommitError::Bad(_))));
    // A version other than 1 or 2 is Bad.
    for v in [0u8, 3, 255] {
        let mut b = bytes.clone();
        b[COMMIT_PREFIX.len()] = v;
        assert!(matches!(Commit::decode(&b), Err(CommitError::Bad(m)) if m.contains("version")), "version {v}");
    }
    // A view kind that this release does not know is Bad: not knowing it is
    // no reason to drop the link.
    let mut b = bytes.clone();
    b[v1.len()] = 2;
    assert!(matches!(Commit::decode(&b), Err(CommitError::Bad(m)) if m.contains("view kind")));
    // SliceRefs gives the tree and the view root.
    use storage_engine::Refs;
    let links = SliceRefs.refs(K_COMMIT, &bytes).unwrap();
    assert_eq!(links, vec![(ObjectId(c.tree.0), metadata::kinds::K_ROOT), (ObjectId(view.root.0), metadata::kinds::K_SFM)]);
    assert_eq!(SliceRefs.refs(K_COMMIT, &v1).unwrap(), vec![(ObjectId(c.tree.0), metadata::kinds::K_ROOT)]);
}

// ── A store with a branch and refs ───────────────────────────────────────────

/// A store of a folder, read through a backend that counts the reads of pack
/// tables (a read that ends at the end of a pack) when armed.
struct Counting {
    m: Arc<dyn SharedPacks>,
    armed: AtomicBool,
    table_reads: AtomicUsize,
}

impl Counting {
    fn arm(&self) {
        self.table_reads.store(0, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }
}

impl SharedPacks for Counting {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        if self.armed.load(Ordering::SeqCst) && off + buf.len() as u64 >= name.len {
            self.table_reads.fetch_add(1, Ordering::SeqCst);
        }
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.m.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: SnapName, from: &fs::File) -> storage::Result<()> {
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// The engine store of the folder `dir`, with a counting pack backend.
fn engine(dir: &Path) -> (Store, Arc<Counting>) {
    let mut store = ChunkStore::prepare(chunk_store::engine::dir_store_with(dir, SYNC).unwrap(), &metadata::refs::options()).unwrap();
    let counting = Arc::new(Counting { m: Arc::clone(&store.packs), armed: AtomicBool::new(false), table_reads: AtomicUsize::new(0) });
    store.packs = counting.clone();
    (store, counting)
}

fn map(dir: &Path) -> (RefMap, Arc<Counting>) {
    let (store, counting) = engine(dir);
    (RefMap::new(store, metadata::refs::options(), dir.to_path_buf(), NODE, None), counting)
}

fn fresh(n: u8) -> Fresh {
    Fresh { ms: 1_700_000_000_000 + u64::from(n) * 1000, rand: [n; 10] }
}

/// Every object is dead that no root keeps: the collector acts at once.
fn collect_all(store: &Store) {
    let o = CollectOptions { grace: Duration::ZERO, dead_one_of: u64::MAX, ..CollectOptions::default() };
    collect(store, &SliceRefs, &o).unwrap();
}

/// A read-only front on the packs of `dir`.
fn reader(dir: &Path) -> ChunkStore {
    let (store, _) = engine(dir);
    ChunkStore::new(store, Options { read_only: true, ..metadata::refs::options() }).unwrap()
}

/// One session on the branch `name` of `dir`: `f` gets the metadata store
/// (loaded from the head, with the refs and a write log attached) and the
/// front. Then a commit if `commit`, and a close.
fn session<T>(dir: &Path, name: &str, commit: bool, f: impl FnOnce(&DictMetadataStore, &ChunkStore) -> T) -> T {
    let (io, log) = StoreIo::open_on_with(dir, name, SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let io = Arc::new(Mutex::new(io));
    let mut meta = match cs.branch_head() {
        Some(head) => {
            let h = read_head(&cs, &head).unwrap();
            let meta = DictMetadataStore::load_from_root(io, &h.root).unwrap();
            meta.attach_refs(RefsInit { node_id: NODE, head: Some((h.commit, h.root)), note: head.note.clone() });
            meta
        }
        None => {
            let mut props = Props::new(RefId::new_v7(1_700_000_000_000, [9; 10]), RefKind::Branch, 1_700_000_000);
            props.name = Some(name.to_owned());
            let meta = DictMetadataStore::new(io);
            meta.attach_refs(RefsInit { node_id: NODE, head: None, note: props.encode().unwrap() });
            meta
        }
    };
    meta.set_wal(create_wal(WalConfig::PerOp, log).unwrap());
    let out = f(&meta, &cs);
    if commit {
        meta.commit().unwrap();
    }
    meta.shutdown_wal().unwrap();
    drop(meta);
    cs.close().unwrap();
    out
}

/// A file `name` in the root with `bytes`: its content key.
fn add_file(meta: &DictMetadataStore, cs: &ChunkStore, name: &str, bytes: &[u8]) -> ObjectKey {
    let ino = meta.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
    meta.link(1, name, ino).unwrap();
    let key = put_value(cs, bytes).unwrap();
    meta.set_manifest(ino, &[key]).unwrap();
    key
}

/// A view made as a tar view is: literal bytes of its own (a header), every
/// chunk of the content `file` as an entry, and literal bytes again (padding).
struct Made {
    root: ObjectId,
    bytes: Vec<u8>,
    /// The chunks of the literal bytes.
    literals: Vec<ObjectId>,
    /// The chunks that the view shares with the file.
    shared: Vec<ObjectId>,
}

fn make_view(cs: &ChunkStore, file: &ObjectKey, file_bytes: &[u8], seed: u64) -> Made {
    let head = noise(seed, 1536);
    let tail = noise(seed + 1, 700);
    let mut w = FileWriter::new();
    w.write(cs, &head).unwrap();
    let mut shared = Vec::new();
    for_each_entry(cs, to_id(file), |id, len| shared.push((id, len))).unwrap();
    for (id, len) in &shared {
        w.push_chunk(cs, *id, *len).unwrap();
    }
    w.write(cs, &tail).unwrap();
    let root = w.finish(cs).unwrap();
    let mut entries = Vec::new();
    for_each_entry(cs, root, |id, _| entries.push(id)).unwrap();
    let shared: Vec<ObjectId> = shared.into_iter().map(|(id, _)| id).collect();
    let literals = entries.into_iter().filter(|id| !shared.contains(id)).collect();
    Made { root, bytes: [head.as_slice(), file_bytes, &tail].concat(), literals, shared }
}

/// The SFM1 nodes of the content `root` (its objects that are not level-0
/// entries).
fn nodes_of(cs: &ChunkStore, root: ObjectId) -> Vec<ObjectId> {
    let mut chunks = Vec::new();
    for_each_entry(cs, root, |id, _| chunks.push(id)).unwrap();
    file_objects(cs, root).unwrap().into_iter().filter(|id| !chunks.contains(id)).collect()
}

/// Commit a commit object to the branch of `cs` with the tree of `head`, the
/// head commit as its parent and `view`. Returns its key.
fn commit_view(cs: &ChunkStore, log: &BranchLog, head: Head, note: &[u8], view: ObjectId) -> ObjectKey {
    let c = Commit {
        tree: head.root,
        parents: vec![head.commit],
        time: 1_765_500_000,
        node: NODE,
        message: Some("a tar view".into()),
        view: Some(View { kind: VIEW_TAR_V1, root: ObjectKey(view.0) }),
    };
    let key = put_object(cs, K_COMMIT, &c.encode()).unwrap();
    cs.commit_branch(log, to_id(&key), K_COMMIT, note, None).unwrap();
    key
}

/// The whole content `root`, read through `cs`.
fn read_all(cs: &ChunkStore, root: ObjectId) -> Vec<u8> {
    let mut r = FileReader::open(cs, root).unwrap();
    let len = r.len() as usize;
    r.read(cs, 0, len).unwrap()
}

/// A branch `src` of `dir` with one commit of a file `f` (its bytes and
/// content key), then a commit with a view of it made in the same session.
/// Returns the file bytes, the file key, the view and the view commit.
fn branch_with_view(dir: &Path) -> (Vec<u8>, ObjectKey, Made, ObjectKey) {
    let bytes = noise(1, 200 << 10);
    let file = session(dir, "src", true, |meta, cs| add_file(meta, cs, "f", &bytes));
    let (io, log) = StoreIo::open_on_with(dir, "src", SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let engine_head = cs.branch_head().unwrap();
    let head = read_head(&cs, &engine_head).unwrap();
    let made = make_view(&cs, &file, &bytes, 100);
    let commit = commit_view(&cs, &log, head, &engine_head.note, made.root);
    drop(io);
    cs.close().unwrap();
    (bytes, file, made, commit)
}

/// D-2: the collector follows the view link. A round keeps every object of
/// the view while the head commit links it. After the branch moves to a
/// commit with no view, a round frees the chunks of the view's own bytes, and
/// keeps the file chunks that the new tree still uses.
#[test]
fn a_collector_round_keeps_the_view() {
    let _dog = watchdog("a_collector_round_keeps_the_view", LIMIT);
    let dir = TempDir::new().unwrap();
    let (bytes, _file, made, _) = branch_with_view(dir.path());
    assert!(!made.literals.is_empty() && made.shared.len() > 3, "{} literal and {} shared chunks", made.literals.len(), made.shared.len());
    let (store, _) = engine(dir.path());

    collect_all(&store);
    let after = reader(dir.path());
    for id in file_objects(&after, made.root).unwrap() {
        assert!(after.contains(&id), "the view object {id:?} is kept");
    }
    assert!(read_all(&after, made.root) == made.bytes, "the view reads back whole");
    drop(after);

    // The branch moves on: a commit with a new file and no view.
    session(dir.path(), "src", true, |meta, cs| {
        add_file(meta, cs, "g", b"one more file");
    });
    collect_all(&store);
    let after = reader(dir.path());
    for id in &made.literals {
        assert!(!after.contains(id), "the literal chunk {id:?} of the dead view is freed");
    }
    for id in &made.shared {
        assert!(after.contains(id), "the file chunk {id:?} is kept: the tree still uses it");
    }
    // The tree of the new head still has the file, whole.
    let head = read_head(&after, &store.branch("src").unwrap()).unwrap();
    let after = Arc::new(after);
    let meta = DictMetadataStore::load_from_root(Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(&after)))), &head.root).unwrap();
    let ino = meta.lookup(1, "f").unwrap();
    let key = meta.get_manifest(ino).unwrap()[0];
    assert!(read_all(&after, to_id(&key)) == bytes, "the file reads back whole");
}

/// D-2, D-7: a tag of a commit with a view (here the head) gets a snapshot
/// object with the SFM1 nodes of the view and the place of each view chunk.
/// A reader of the tag reads the whole view with no read of a pack table.
#[test]
fn a_tag_has_the_view_in_its_snapshot_object() {
    let _dog = watchdog("a_tag_has_the_view_in_its_snapshot_object", LIMIT);
    let dir = TempDir::new().unwrap();
    let (_, _, made, commit) = branch_with_view(dir.path());
    let (refs, counting) = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    assert_eq!(src.commit_key(), commit);
    let tag = refs.tag(Some("with-view"), commit, &src, fresh(1)).unwrap();
    let store = refs.store();
    let name = store.tag(&tag.engine_name).unwrap().snap.expect("the tag has a snapshot object");

    let packs = Arc::clone(&store.packs);
    let read = move |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        let n = packs.snap_read(name, off, buf)?;
        assert_eq!(n, buf.len(), "a short read of a snapshot object");
        Ok(())
    };
    let object = SnapshotReader::open(read, name.len, store.hasher).unwrap();
    let front = reader(dir.path());
    let nodes = nodes_of(&front, made.root);
    assert!(!nodes.is_empty());
    for id in &nodes {
        assert!(object.node(id).unwrap().is_some(), "the view node {id:?} is in the snapshot object");
    }
    for id in made.literals.iter().chain(&made.shared) {
        assert!(object.place(id).unwrap().is_some(), "the snapshot object places the view chunk {id:?}");
    }
    drop(front);

    counting.arm();
    let r = storage_engine::Reader::open_tag(store, &tag.engine_name, true).unwrap();
    let cs = ChunkStore::on_reader(store.clone(), r, metadata::refs::options()).unwrap();
    assert!(read_all(&cs, made.root) == made.bytes, "the view reads back whole from the tag");
    cs.close().unwrap();
    assert_eq!(counting.table_reads.load(Ordering::SeqCst), 0, "a reader of the tag reads no pack table");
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

/// D-2, T-49-08: a tag of an older commit (the `adopt_older` path of
/// `RefMap::tag`) pins the objects of its view, so a collector round after
/// the tag keeps them, and the tag reads the whole view. The view is in a
/// pack of its own (a session that writes only the view), so no pin of the
/// tree or of the commit object keeps it by chance.
#[test]
fn a_tag_of_an_older_commit_pins_its_view() {
    let _dog = watchdog("a_tag_of_an_older_commit_pins_its_view", LIMIT);
    let dir = TempDir::new().unwrap();
    let bytes = noise(2, 200 << 10);
    let file = session(dir.path(), "src", true, |meta, cs| add_file(meta, cs, "f", &bytes));
    // The view alone in one session, the commit that links it in the next.
    let made = session(dir.path(), "src", false, |_, cs| make_view(cs, &file, &bytes, 200));
    let (io, log) = StoreIo::open_on_with(dir.path(), "src", SYNC).unwrap();
    let cs = Arc::clone(io.store());
    let engine_head = cs.branch_head().unwrap();
    let head = read_head(&cs, &engine_head).unwrap();
    let older = commit_view(&cs, &log, head, &engine_head.note, made.root);
    drop((io, log));
    cs.close().unwrap();
    // A newer commit with no view.
    session(dir.path(), "src", true, |meta, cs| {
        add_file(meta, cs, "g", b"one more file");
    });

    let (refs, _) = map(dir.path());
    let src = refs.resolve("src", |_| true).unwrap();
    assert_ne!(src.commit_key(), older);
    assert!(commits(&refs, &src).contains(&older));
    let tag = refs.tag(Some("older"), older, &src, fresh(2)).unwrap();
    collect_all(refs.store());

    let after = reader(dir.path());
    for id in file_objects(&after, made.root).unwrap() {
        assert!(after.contains(&id), "the view object {id:?} is kept");
    }
    drop(after);
    let cs = refs.open_front(&tag).unwrap();
    assert!(read_all(&cs, made.root) == made.bytes, "the tag reads the whole view");
    let _ = cs.close();
}
