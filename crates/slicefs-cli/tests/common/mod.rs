//! Helpers shared by the test binaries that crash and replay a store: a new
//! file system with a write log, what a mount after a crash does (the last
//! root, then the replay of the log), and a dump of the tree to compare the
//! two. Each binary uses a subset.
#![allow(dead_code, reason = "each test binary uses only some of the helpers")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use metadata::registry::Registry;
use metadata::store::{DictMetadataStore, RefsInit};
use metadata::store_io::StoreIo;
use metadata::wal::{create_wal, WalConfig};
use slicefs_cli::filesystem::SliceFsFilesystem;
use slicefs_cli::oplog;
use slicefs_traits::metadata::{InodeMeta, MetadataStore};

const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;

/// Bytes `dump` reads at a time: a file is never read whole.
const DUMP_PIECE: u64 = 64 << 10;

/// The branch that the helpers below write: the branch of this host, the one
/// that `seed`, `mount` and the offline commands use when a test names no
/// `--branch`.
pub fn branch() -> String {
    slicefs_cli::host::default_branch().unwrap()
}

/// A front and a journal on the branch of this host, as `StoreIo::open_on_branch`
/// gives them for the metadata tests (the store directory holds the journal in
/// `local/`).
pub fn open_on_host(store: &Path) -> (StoreIo, Arc<storage_engine::BranchLog>) {
    StoreIo::open_on(store, &branch()).unwrap()
}

/// A front on the branch of this host of `store`, with its journal in `local/` of
/// the store. A crashed test store is opened again with the same call.
pub fn branch_front(store: &Path, opts: chunk_store::Options) -> (Arc<chunk_store::ChunkStore>, Arc<storage_engine::BranchLog>) {
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).unwrap(), &opts).unwrap();
    let (writer, log) = storage_engine::BranchLog::open(&es, &branch(), &store.join("local")).unwrap();
    (Arc::new(chunk_store::ChunkStore::on_branch(es, writer, opts).unwrap()), Arc::new(log))
}

/// A new store at `store` with a write log in mode `config`, committed once.
pub fn new_fs_with(store: &Path, config: WalConfig) -> SliceFsFilesystem {
    new_fs_with_options(store, config, metadata::refs::options())
}

/// `new_fs_with` with chunk store options (for example a short
/// `store_wait`, which makes a slow background sync a busy store).
pub fn new_fs_with_options(store: &Path, config: WalConfig, opts: chunk_store::Options) -> SliceFsFilesystem {
    let (cs, log) = branch_front(store, opts);
    let wal = create_wal(config, log).unwrap();
    let io = Arc::new(Mutex::new(StoreIo::new(store, cs)));
    let mut meta = DictMetadataStore::new(io.clone());
    meta.set_wal(wal);
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    fs.meta().commit().unwrap();
    fs
}

/// The head of the branch of this host (the one that `seed` made): the head
/// record, read with a reader of the branch. `None` before any commit.
pub fn seeded_head(store: &Path, io: &Arc<Mutex<StoreIo>>) -> Option<metadata::head::HeadRecord> {
    let branch = slicefs_cli::host::default_branch().unwrap();
    let es = chunk_store::engine::dir_store(store).unwrap();
    let reader = storage_engine::Reader::open_branch(&es, &branch, false).ok()?;
    let cs = Arc::clone(io.lock().unwrap().store());
    Some(metadata::head::read_head(&cs, reader.commit()).unwrap())
}

/// The store of the last head, attached to its owner ref as a mount does
/// (`mount::load_store`): the owner, the node ID of the header (all zero when
/// the store has no header), the head and the registry of the head record. A
/// store loaded with `load_from_root` alone is detached: its next commit
/// would write owner NIL and an empty registry, and drop the refs of the store.
pub fn load_attached(store: &Path, io: Arc<Mutex<StoreIo>>) -> DictMetadataStore {
    let record = seeded_head(store, &io).expect("a committed head");
    let head = record.head().expect("a head commit");
    let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let node_id = slicefs_cli::header::read(store)
        .unwrap()
        .map(|text| slicefs_cli::header::parse(store, &text).unwrap())
        .and_then(|h| h.node())
        .unwrap_or([0; 16]);
    meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry: record.registry().unwrap() });
    meta
}

/// [`load_attached`] on a store whose journal `log` is open: the registry has the
/// ref records of the journal that no commit covers, as a mount reads it (a ref
/// that a command put before it ended with no commit is there).
pub fn load_attached_with(store: &Path, io: Arc<Mutex<StoreIo>>, log: &storage_engine::BranchLog) -> DictMetadataStore {
    let record = seeded_head(store, &io).expect("a committed head");
    let head = record.head().expect("a head commit");
    let meta = DictMetadataStore::load_from_root(io, &head.root).unwrap();
    let node_id = slicefs_cli::header::read(store)
        .unwrap()
        .map(|text| slicefs_cli::header::parse(store, &text).unwrap())
        .and_then(|h| h.node())
        .unwrap_or([0; 16]);
    let mut registry = record.registry().unwrap();
    apply_ref_records(log, &mut registry);
    meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry });
    meta
}

/// Applies the ref records of the journal `log` that no commit covers to `registry`.
pub fn apply_ref_records(log: &storage_engine::BranchLog, registry: &mut Registry) {
    use metadata::wal::Record;
    metadata::wal::replay(log, &mut |r| {
        match r {
            Record::RefPut(bytes) => registry.apply_put(metadata::registry::RefEntry::decode(bytes).unwrap()),
            Record::RefDel(id) => {
                registry.apply_del(&id);
            }
            Record::Op(_) => {}
        }
        Ok(())
    })
    .unwrap();
}

/// What a mount after a crash does: the last head, then replay the log.
pub fn reload_and_replay(store: &Path) -> SliceFsFilesystem {
    reload_and_replay_with(store, |_| {})
}

/// `reload_and_replay` with `setup` run on the new file system before replay.
pub fn reload_and_replay_with(store: &Path, setup: impl FnOnce(&SliceFsFilesystem)) -> SliceFsFilesystem {
    let (cs, log) = branch_front(store, metadata::refs::options());
    let io = Arc::new(Mutex::new(StoreIo::new(store, Arc::clone(&cs))));
    let mut meta = match cs.branch_head() {
        Some(commit) => {
            let record = metadata::head::read_head(&cs, &commit).unwrap();
            let head = record.head().expect("a head commit");
            let meta = DictMetadataStore::load_from_root(io.clone(), &head.root).unwrap();
            let node_id = slicefs_cli::header::read(store)
                .unwrap()
                .map(|text| slicefs_cli::header::parse(store, &text).unwrap())
                .and_then(|h| h.node())
                .unwrap_or([0; 16]);
            let mut registry = record.registry().unwrap();
            apply_ref_records(&log, &mut registry);
            meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry });
            meta
        }
        None => DictMetadataStore::new(io.clone()),
    };
    meta.set_wal(create_wal(WalConfig::PerOp, Arc::clone(&log)).unwrap());
    let fs = SliceFsFilesystem::new(meta, io, Some(store.to_path_buf()));
    setup(&fs);
    // The mount's replay: it streams the log (#106).
    oplog::replay_log(&fs, &log).unwrap();
    fs
}

/// The tree root and the registry of the head of the store whose `segments/`
/// folder is `segments_dir` (the shape of `metadata::segment::load_store_from_segments`
/// for the tests that read the head of a store after a seed or a crash). The head
/// is the head record of the branch of this host, or of the branch the branch of this host
/// when a test made the store with `StoreIo::open_on_branch`. A store with no
/// commit gives `None`.
pub fn load_store_from_segments(segments_dir: &Path) -> Result<(Option<slicefs_traits::key::ObjectKey>, Registry), String> {
    let store = segments_dir.parent().ok_or("no store directory")?;
    let host = slicefs_cli::host::default_branch().map_err(|e| e.to_string())?;
    // A store with a header: the hash of the store is the one that its header
    // names. A store with no header (a test that made it with `StoreIo`) has the
    // default hash.
    if slicefs_cli::header::read(store).map_err(|e| e.to_string())?.is_some() {
        let (io, commit) = slicefs_cli::content::store_io_read_branch(store, &host).map_err(|e| e.to_string())?;
        let Some(commit) = commit else { return Ok((None, Registry::new())) };
        let record = metadata::head::read_head(io.store(), &commit).map_err(|e| e.to_string())?;
        return Ok((record.head().map(|h| h.root), record.registry().map_err(|e| e.to_string())?));
    }
    let opts = chunk_store::Options { read_only: true, ..metadata::refs::options() };
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).map_err(|e| e.to_string())?, &opts).map_err(|e| e.to_string())?;
    let Ok(reader) = storage_engine::Reader::open_branch(&es, &host, false) else { return Ok((None, Registry::new())) };
    let commit = reader.commit().clone();
    let cs = chunk_store::ChunkStore::on_reader(es, reader, opts.clone()).map_err(|e| e.to_string())?;
    let record = metadata::head::read_head(&cs, &commit).map_err(|e| e.to_string())?;
    Ok((record.head().map(|h| h.root), record.registry().map_err(|e| e.to_string())?))
}

/// What a commit or a request changes of the branch of this host, for a test
/// that says "nothing was written": the count of the commits of the branch, and
/// the count of the records of its journal that no commit covers (requests and
/// ref records; an open of the branch writes a note that is no record). A store
/// with no commit gives a count of 0. The journal must not be open.
pub fn branch_listing(store: &Path) -> Vec<(String, u64)> {
    let host = branch();
    let commit = slicefs_cli::content::store_io_read_branch(store, &host).ok().and_then(|(_, c)| c);
    let commits = commit.as_ref().map_or(0, |c| c.number);
    let from = commit.and_then(|c| c.cover).map_or(0, |(_, lsn)| lsn);
    let dir = storage_engine::DirHome::new(&store.join("local")).journal_path(&host).unwrap();
    let mut records = 0;
    if dir.is_dir() {
        let read = storage_engine::read_records(&dir, from, &mut |_| {
            records += 1;
            Ok(())
        });
        // A process that has the journal open (a mount) cannot be read as
        // records: its length stands for them (a mount that is open writes no
        // note while it runs).
        if read.is_err() {
            records = std::fs::metadata(dir.join("journal")).map_or(0, |m| m.len());
        }
    }
    vec![("commits".to_owned(), commits), ("records".to_owned(), records)]
}

/// The number of requests in the write log of the branch of `fs`, after the
/// log is synced: the records that no commit covers.
pub fn log_len(fs: &SliceFsFilesystem, _store: &Path) -> usize {
    fs.meta().flush_wal().unwrap();
    let log = fs.meta().branch_log().expect("a write log");
    let mut n = 0;
    metadata::wal::replay(&log, &mut |r| {
        if matches!(r, metadata::wal::Record::Op(_)) {
            n += 1;
        }
        Ok(())
    })
    .unwrap();
    n
}

/// Path -> description of every entry under the root.
pub fn dump(fs: &SliceFsFilesystem) -> BTreeMap<String, String> {
    dump_by(fs, |ino| fs.meta().get_inode(ino).unwrap())
}

/// `dump` as stat sees it: a file with an open write handle shows the size
/// and times of that handle (its overlay is not in the inode until release).
pub fn dump_open(fs: &SliceFsFilesystem) -> BTreeMap<String, String> {
    dump_by(fs, |ino| fs.test_getattr(ino).unwrap())
}

pub fn dump_by(fs: &SliceFsFilesystem, inode: impl Fn(u64) -> InodeMeta) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![(1u64, String::new())];
    while let Some((dir, path)) = todo.pop() {
        for e in fs.meta().list_directory(dir).unwrap() {
            if e.name == "." || e.name == ".." {
                continue;
            }
            let p = format!("{path}/{}", e.name);
            let m = inode(e.ino);
            let mut xattrs: Vec<(String, Vec<u8>)> = fs.meta().list_xattrs(e.ino).unwrap_or_default()
                .into_iter().map(|n| { let v = fs.meta().get_xattr(e.ino, &n).unwrap(); (n, v) }).collect();
            xattrs.sort();
            let body = match m.mode & 0o170_000 {
                S_IFDIR => { todo.push((e.ino, p.clone())); String::new() }
                S_IFREG => format!("content={:x?}", content_hash(fs, e.ino, m.size)),
                0o120_000 => format!("target={}", fs.simulate_readlink(e.ino).unwrap()),
                _ => String::new(),
            };
            out.insert(p, format!(
                "ino={} mode={:o} uid={} gid={} size={} nlinks={} mtime={}.{} ctime={}.{} atime={}.{} xattrs={:?} {body}",
                e.ino, m.mode, m.uid, m.gid, m.size, m.nlinks, m.mtime_sec, m.mtime_nsec, m.ctime_sec, m.ctime_nsec,
                m.atime_sec, m.atime_nsec, xattrs
            ));
        }
    }
    out
}

/// A short content fingerprint (FNV-1a) of the file `ino`, read in pieces;
/// a read past `size` that still gives bytes changes it too.
fn content_hash(fs: &SliceFsFilesystem, ino: u64, size: u64) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut off = 0u64;
    loop {
        let piece = fs.test_read(ino, off, DUMP_PIECE as u32).unwrap();
        if piece.is_empty() {
            return h;
        }
        h = blake_from(h, &piece);
        off += piece.len() as u64;
        if off > size {
            return h;
        }
    }
}

fn blake_from(h: u64, data: &[u8]) -> u64 {
    data.iter().fold(h, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// The keys where two dumps differ, with both values (at most `n`).
pub fn first_differences(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>, n: usize) -> Vec<String> {
    let keys: std::collections::BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    keys.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .take(n)
        .map(|k| format!("{k}: live={:?} replayed={:?}", a.get(k), b.get(k)))
        .collect()
}

/// The pack files of the store at `store` (`pack/<writer>/<number>-<length>`):
/// each path below `pack/` and its size, sorted. A command that writes no
/// object makes and changes no pack file, so a test compares this before and
/// after it (the engine front has no object count of a store that is only
/// read).
pub fn pack_state(store: &Path) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut todo = vec![store.join("pack")];
    while let Some(dir) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            if m.is_dir() {
                todo.push(e.path());
            } else {
                out.push((e.path().strip_prefix(store).unwrap().display().to_string(), m.len()));
            }
        }
    }
    out.sort();
    out
}

/// A `StoreIo` on a front with a small pack (512 KiB). The front keeps up to
/// one open pack and two sealed packs in RAM; with the default pack (32 MiB)
/// that is a fixed cost that hides what a memory test measures (the dirty
/// bytes of the open files), so the test takes a small one.
pub fn small_pack_io(store: &Path) -> StoreIo {
    let cs = chunk_store::ChunkStore::open_tuned(store, metadata::refs::options(), |t| {
        t.pack_bytes = 512 << 10;
        t.max_object = 128 << 10;
    })
    .unwrap();
    StoreIo::new(store, Arc::new(cs))
}

/// [`small_pack_io`] on the branch of this host, with its journal: for a test that
/// makes a write log with `create_wal`.
pub fn small_pack_io_branch(store: &Path) -> (StoreIo, Arc<storage_engine::BranchLog>) {
    let opts = metadata::refs::options();
    let mut es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).unwrap(), &opts).unwrap();
    es.t.pack_bytes = 512 << 10;
    es.t.max_object = 128 << 10;
    let (writer, log) = storage_engine::BranchLog::open(&es, &branch(), &store.join("local")).unwrap();
    (StoreIo::new(store, Arc::new(chunk_store::ChunkStore::on_branch(es, writer, opts).unwrap())), Arc::new(log))
}

/// Damage the object `id` on disk (the stores are closed): flip the first
/// stored byte of its record in the pack file that has it. The table of a
/// pack has, for each object, its ID, then the offset and the stored length
/// (4 bytes each, little endian); a copy of the ID that is not such an entry
/// is skipped. Returns the path of the pack and its bytes before the flip, so
/// a test can put them back. A read of `id` gives `Corrupt` after it.
pub fn damage_object(store: &Path, id: &chunk_store::ObjectId) -> (PathBuf, Vec<u8>) {
    let mut packs = Vec::new();
    for writer in std::fs::read_dir(store.join("pack")).unwrap() {
        let writer = writer.unwrap().path();
        if writer.is_dir() {
            packs.extend(std::fs::read_dir(&writer).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_file()));
        }
    }
    packs.sort();
    for pack in packs {
        let good = std::fs::read(&pack).unwrap();
        let mut from = 0;
        while let Some(p) = good[from..].windows(id.0.len()).position(|w| w == id.0) {
            let entry = from + p;
            from = entry + 1;
            let field = |k: usize| good.get(entry + id.0.len() + k..entry + id.0.len() + k + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
            let (Some(off), Some(stored)) = (field(0), field(4)) else { continue };
            if stored == 0 || off + stored > entry {
                continue;
            }
            let mut bad = good.clone();
            bad[off] ^= 0x5a;
            std::fs::write(&pack, &bad).unwrap();
            let cs = slicefs_cli::content::open_read_only(store).unwrap();
            if matches!(cs.read(id), Err(chunk_store::Error::Corrupt(_))) {
                return (pack, good);
            }
            drop(cs);
            std::fs::write(&pack, &good).unwrap();
        }
    }
    panic!("no record of {id:?} could be damaged");
}

/// The header text of `store`: the object under the tag `sys/format`.
pub fn header_text(store: &Path) -> String {
    slicefs_cli::header::read(store).unwrap().expect("the store has a header")
}

/// Make the store directory `dir` with the header `text` and nothing else, with
/// the hash that the `hash` line of the text names. For a test that needs a
/// header that `seed` does not write (a header is never rewritten).
pub fn make_header(dir: &Path, text: &str) {
    let hasher = text
        .lines()
        .find_map(|l| l.strip_prefix("hash "))
        .and_then(chunk_store::hasher_by_name)
        .unwrap_or(chunk_store::DEFAULT_HASHER);
    make_header_with(dir, hasher, text);
}

/// [`make_header`] with the hash `hasher` for the id of the header object, whatever
/// the text says (a test of a `hash` line that does not match its id).
pub fn make_header_with(dir: &Path, hasher: &'static dyn chunk_store::ObjectHasher, text: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let mut engine = chunk_store::engine::dir_store(dir).unwrap();
    engine.hasher = hasher;
    slicefs_cli::header::create_text(dir, &engine, text).unwrap();
}


/// A front and a journal on the branch of this host, with the checks of a
/// writer (the store header is read): what the commands of the binary open.
pub fn branch_io(store: &Path) -> (StoreIo, Arc<storage_engine::BranchLog>) {
    slicefs_cli::content::store_io_on_branch(store, &branch(), None, None).unwrap()
}

/// The journal of a branch that no process has open: the requests that no
/// commit covers.
#[derive(Debug)]
pub struct Log {
    pub pending: usize,
}

impl Log {
    pub fn is_empty(&self) -> bool {
        self.pending == 0
    }

    pub fn len(&self) -> usize {
        self.pending
    }
}

/// What the old scan of the segments gave: the head, the registry, and the
/// log of the branch of this host (a store that no process has open).
#[derive(Debug)]
pub struct Scan {
    pub head: Option<metadata::head::Head>,
    pub registry: Registry,
    pub log: Log,
}

impl Scan {
    /// The GC roots of this state: every ref of the registry and the head.
    pub fn gc_roots(&self, io: &mut impl metadata::store_io::NodeRead) -> Result<metadata::gc::GcRoots, metadata::registry::RegistryError> {
        let mounted = self.head.as_ref().map(|h| (&h.commit, &h.root));
        self.registry.gc_roots(mounted, io)
    }
}

/// Reads the branch of this host: its head record, and the ref records and
/// the requests of its journal that no commit covers.
pub fn scan_store(store: &Path) -> Scan {
    let state = slicefs_cli::branch_read::read(store).unwrap();
    Scan { head: state.head, registry: state.registry, log: Log { pending: state.pending } }
}

/// `Refs` that finds no reference: a front with it writes a head record that
/// the front of SliceFS refuses to put (a damaged registry, a ref on an object
/// that is not a commit), as damage or an old build would.
struct NoRefs;

impl storage_engine::Refs for NoRefs {
    fn refs(&self, _: u8, _: &[u8]) -> storage_engine::Result<Vec<(chunk_store::ObjectId, u8)>> {
        Ok(Vec::new())
    }
}

/// Commits the head record `record` to the branch of this host with a front
/// that checks nothing of it (see [`NoRefs`]). The store is closed after it.
pub fn write_head(store: &Path, record: &metadata::head::HeadRecord) {
    let opts = chunk_store::Options { refs: Some(Arc::new(NoRefs)), ..metadata::refs::options() };
    let es = chunk_store::ChunkStore::prepare(chunk_store::engine::dir_store(store).unwrap(), &opts).unwrap();
    let (writer, log) = storage_engine::BranchLog::open(&es, &branch(), &store.join("local")).unwrap();
    let cs = chunk_store::ChunkStore::on_branch(es, writer, opts).unwrap();
    let id = cs.put_kind(metadata::kinds::K_HEAD, &record.encode()).unwrap();
    cs.commit_branch(&log, id, metadata::kinds::K_HEAD, &[], None).unwrap();
    drop(log);
    cs.close().unwrap();
}

/// The type byte of a `RefPut` record of the journal (`metadata::wal`).
pub const REC_REF_PUT: u8 = 0x05;

/// Appends a raw record to the journal of the branch of this host: `kind`, then
/// `payload`. The journal is synced. The store is closed after it.
pub fn append_record(store: &Path, kind: u8, payload: &[u8]) {
    let (io, log) = branch_io(store);
    log.append(&[&[kind][..], payload].concat()).unwrap();
    log.sync().unwrap();
    let cs = Arc::clone(io.store());
    drop(log);
    drop(io);
    cs.close().unwrap();
}

/// A crash of the mount that owns `fs`: nothing is committed, flushed or
/// destroyed by the test. The file system is dropped, which does what the
/// operating system does to a process that dies: the memory is gone (the
/// records that a write log held in RAM are lost, the files that were not
/// flushed are lost), the lock of the journal and the lease of the branch are
/// given back (the lease of a dead process would be taken over without a wait
/// on the same host), and the journal file keeps what was written to it. The
/// drop also syncs the objects of the front (`Writer::close`); that cannot
/// lose a state that a real crash would keep, because an object that no commit
/// names is never read. `std::mem::forget` is not used: it would keep the
/// journal lock and the lease of this process, and the next open would be
/// `BranchBusy`.
pub fn crash(fs: SliceFsFilesystem) {
    drop(fs);
}

/// The ref records (`RefPut` and `RefDel`) of the journal of the branch of this
/// host that no commit covers (the journal is not open).
pub fn journal_ref_records(store: &Path) -> usize {
    let host = branch();
    let from = slicefs_cli::content::store_io_read_branch(store, &host).ok().and_then(|(_, c)| c).and_then(|c| c.cover).map_or(0, |(_, lsn)| lsn);
    let dir = storage_engine::DirHome::new(&store.join("local")).journal_path(&host).unwrap();
    if !dir.is_dir() {
        return 0;
    }
    let mut n = 0;
    storage_engine::read_records(&dir, from, &mut |rec| {
        if matches!(metadata::wal::decode_record(rec), Ok(metadata::wal::Record::RefPut(_) | metadata::wal::Record::RefDel(_))) {
            n += 1;
        }
        Ok(())
    })
    .unwrap();
    n
}
