//! `ChunkStore`: the `ChunkStore` object API over the engine.
//!
//! The front keeps the calls that metadata, prolly and the file code use
//! (`put`, `read`, `get`, `contains`, `sync`, `close`, ...). A writable front
//! holds one engine [`Writer`] (tag-less: it has a lease, and no branch). A
//! read-only front holds one engine [`Reader`] of every pack, and makes no
//! lease. A hash-only front ([`ChunkStore::hash_only`]) holds no engine part:
//! it gives the IDs of a writer and writes nothing to the store. Nothing here
//! caches an object: a read gives the bytes that were asked for, and no more.
//!
//! This is the store of every call site of SliceFS.
//!
//! # Hash and chunk profile
//!
//! A store has one hash and one chunk profile, fixed when it is made. The
//! caller takes both from the header of the store and gives them in
//! [`Options`]. The front sets the hasher of the engine store from them,
//! and the sizes of the engine from the profile (`Tuning::for_chunk_max`), so
//! a profile with chunks up to 16 MiB works.
//!
//! # Errors
//!
//! [`map_err`] decides what a user sees. A backend that fails is `Io`, never
//! `Corrupt`: `metadata` turns each other kind into "damaged". A lost lease
//! sets the `failed` flag, and each later write is an `Io` error.
//!
//! # Limits of the front
//!
//! - An object is at most `Tuning::max_object` bytes (1 MiB, or the max chunk
//!   of the profile when that is more; at most 16 MiB): a longer one is
//!   `TooLarge`.
//! - The zstd level 0 is the default level of zstd (3), not "no compression".
//! - [`ChunkStore::stored_len`] is the length of the object, not of its stored
//!   form: the engine does not tell the stored length.
//! - The lease of a writer must be renewed: call [`ChunkStore::renew`] at a
//!   fixed time (`Tuning::renew`).

use crate::hash_only::{HashOnly, Keep};
use crate::sync::{assert_none_at_least, Rank};
use crate::{hasher_by_tag, ChunkProfile, Error, GcState, ObjectHasher, ObjectId, Result, DEFAULT_HASHER, ID_LEN};
use object_core::extsort;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use storage::mem_shared::MemShared;
use storage::{ErrorKind, FileSync, Lsn, SharedDir};
use storage_engine::{BranchLog, Clock, Commit, Put, Reader, SlotWait, Store, Tuning, Writer};

/// The text of each write after the lease was lost.
const LOST: &str = "the lease of the store is lost, so it writes no more; open the store again";

/// The text of a read through a reader whose hold was lost: the collector may
/// have freed the data of its commit. It is an I/O error, never damaged data.
const HOLD_LOST: &str = "the hold on this commit is lost, so the collector may have freed its data; open the commit again";

/// The text of a batched read (`read_many_into`) on a hash-only front.
const HASH_ONLY_BATCH: &str = "a hash-only chunk store has no batched read: it reads one kept object at a time";
/// The text of a call that needs the writer, on a hash-only front.
const HASH_ONLY: &str = "a hash-only chunk store has no writer: it does not publish, commit or write to the store";

/// Options of a front.
#[derive(Clone)]
pub struct Options {
    /// The zstd level of new objects. 0 is the default level of zstd.
    pub zstd_level: i32,
    /// The directory of temporary files. `None`: `local/scratch` below the
    /// directory of the store.
    pub scratch: Option<PathBuf>,
    /// Open to read only: no lease, and each write is an error.
    pub read_only: bool,
    /// The hash of the IDs of new objects: the hash of the store. The caller
    /// takes it from the header of the store.
    pub hasher: &'static dyn ObjectHasher,
    /// The chunk profile of the store. Its max chunk (at most 16 MiB) sets the
    /// sizes of the engine. The caller takes it from the header of the store.
    pub profile: ChunkProfile,
    /// How to find the links of an object of a kind (the `Refs` of the
    /// collector of the same store). [`ChunkStore::put_kind`] needs it for each
    /// kind but 0. `None`: such a put is an error. The default is
    /// [`crate::file::SfmRefs`] (chunks and SFM1 nodes). A caller that writes
    /// more kinds gives the same object that it gives to
    /// `storage_engine::collect`, so a writer and the collector cannot
    /// disagree about links.
    pub refs: Option<Arc<dyn storage_engine::Refs>>,
}

impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("zstd_level", &self.zstd_level)
            .field("scratch", &self.scratch)
            .field("read_only", &self.read_only)
            .field("hasher", &self.hasher)
            .field("profile", &self.profile)
            .field("refs", &self.refs.is_some())
            .finish()
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            zstd_level: 1,
            scratch: None,
            read_only: false,
            hasher: DEFAULT_HASHER,
            profile: ChunkProfile::DEFAULT,
            refs: Some(Arc::new(crate::file::SfmRefs)),
        }
    }
}

/// What the front holds of the engine.
enum Engine {
    /// The writer, or `None` after `close`.
    Write(Box<RwLock<Option<Writer>>>),
    /// A reader of every pack.
    Read(Box<Reader>),
    /// No engine part: the IDs of a writer, and the kept objects on host
    /// scratch ([`ChunkStore::hash_only`]).
    HashOnly(Box<HashOnly>),
}

/// The engine behind the `ChunkStore` object API.
pub struct ChunkStore {
    engine: Engine,
    /// The store of the engine, with the tuning of this front.
    store: Store,
    /// The lease is lost: each write is an error.
    failed: AtomicBool,
    /// The drop keeps the lease of the branch, as a crash does
    /// ([`ChunkStore::keep_lease_at_drop`]).
    keep_lease: AtomicBool,
    /// The zstd level of the writer.
    level: AtomicI32,
    /// The hash of the store.
    hasher: &'static dyn ObjectHasher,
    /// The chunk profile of the store.
    profile: ChunkProfile,
    /// The links of objects of a kind, for `put_kind`.
    refs: Option<Arc<dyn storage_engine::Refs>>,
    /// The zero chunk, made at the first call.
    zero: OnceLock<(Vec<ObjectId>, Vec<u8>)>,
    /// A directory that this front made, and removes at the end.
    owned_scratch: Option<PathBuf>,
    /// The writer is the writer of a branch ([`ChunkStore::on_branch`]): the
    /// zstd level is the one of its open, and a commit goes through
    /// [`ChunkStore::commit_branch`].
    on_branch: bool,
    /// Calls of `put` that the engine took, and their bytes.
    puts: AtomicU64,
    put_bytes: AtomicU64,
    /// `put_bytes` at the last sync that was logged (`LOG_SYNCS`).
    logged_bytes: AtomicU64,
    /// The work of the file READs (`read_counters`).
    reads: ReadCounters,
}

/// The work of the file READs of a front since it was made (see
/// [`ChunkStore::read_counters`]): for tests that bound the syscalls and the
/// copies of a READ.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadCounts {
    /// Calls of `FileReader::read_into` that read bytes.
    pub reads: u64,
    /// Preads of pack bytes.
    pub preads: u64,
    /// Bytes that preads put into extent buffers.
    pub extent_bytes: u64,
    /// Bytes written into decode buffers (decompressed chunks, copies from
    /// the packs in RAM of a writer).
    pub decoded_bytes: u64,
    /// Bytes copied into the own buffer of a reply.
    pub copied_bytes: u64,
    /// Chunks that READs sent to the batch fetch: each one is fetched and
    /// checked once by the engine. A chunk served from the slot of a reader
    /// or from the zero run does not count. So READs inside one chunk that
    /// is larger than them count it once while it stays in the slot.
    pub decodes: u64,
    /// Manifest nodes that readers loaded from the store.
    pub node_loads: u64,
}

/// The counters of [`ReadCounts`]: one relaxed add per field and READ.
#[derive(Default)]
struct ReadCounters([AtomicU64; 7]);

impl ReadCounters {
    fn add(&self, c: &ReadCounts) {
        let v = [c.reads, c.preads, c.extent_bytes, c.decoded_bytes, c.copied_bytes, c.decodes, c.node_loads];
        for (a, n) in self.0.iter().zip(v) {
            a.fetch_add(n, Ordering::Relaxed);
        }
    }

    fn get(&self) -> ReadCounts {
        let [reads, preads, extent_bytes, decoded_bytes, copied_bytes, decodes, node_loads] = self.0.each_ref().map(|a| a.load(Ordering::Relaxed));
        ReadCounts { reads, preads, extent_bytes, decoded_bytes, copied_bytes, decodes, node_loads }
    }
}

/// What a front has put since it was made (see [`ChunkStore::put_counts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PutCounts {
    /// Calls of `put` that were taken, with a dedup hit or not.
    pub puts: u64,
    /// The bytes of those objects, before compression.
    pub bytes: u64,
}

/// What the engine says, as the error that a user must see. Pure: the flag of
/// a lost lease is set by [`ChunkStore`], which calls this.
///
/// | Engine | Front |
/// |---|---|
/// | `Store` of any kind but `NoSpace` and `Corrupt`, `Unfinished`, `Io`, `LeaseLost`, `BranchBusy`, `NameTaken`, `CollectorBusy`, `Stopped`, `NotFound`, `BadInput` | `Io` |
/// | `Store` of kind `NoSpace` | `Io` of kind `StorageFull` |
/// | `Store` of kind `Corrupt`, `Corrupt` | `Corrupt` |
/// | `Busy` | `Io` of kind `TimedOut` (`is_store_busy` is true) |
/// | `Missing` | `Missing` |
pub fn map_err(e: storage_engine::Error) -> Error {
    use storage_engine::Error as E;
    match e {
        E::Store(s) if s.kind == ErrorKind::NoSpace => Error::Io(io::Error::new(io::ErrorKind::StorageFull, s)),
        E::Store(s) if s.kind == ErrorKind::Corrupt => Error::Corrupt(s.to_string()),
        E::Store(s) | E::Unfinished(s) => Error::Io(io::Error::other(s)),
        E::Io(e) => Error::Io(e),
        E::Corrupt(what) => Error::Corrupt(what),
        E::Missing(id) => Error::Missing(id),
        E::LeaseLost => Error::Io(io::Error::other(LOST)),
        E::Busy(wait) => crate::slot_busy(wait),
        E::BranchBusy => Error::Io(io::Error::other("another live writer has this branch")),
        E::NameTaken => Error::Io(io::Error::other("the name is taken, or was used before")),
        E::CollectorBusy => Error::Io(io::Error::other("another collector runs")),
        E::Stopped => Error::Io(io::Error::other("the call was stopped")),
        E::NotFound => Error::Io(io::Error::new(io::ErrorKind::NotFound, "it does not exist")),
        E::BadInput(why) => Error::Io(io::Error::new(io::ErrorKind::InvalidInput, why)),
    }
}

/// [`map_err`] for a read through a reader: a lost hold has its own text.
fn read_err(e: storage_engine::Error) -> Error {
    match e {
        storage_engine::Error::LeaseLost => Error::Io(io::Error::other(HOLD_LOST)),
        e => map_err(e),
    }
}

fn level_ok(level: i32) -> bool {
    zstd::compression_level_range().contains(&level)
}

fn unlock<T>(r: std::sync::LockResult<T>) -> T {
    r.unwrap_or_else(|e| e.into_inner())
}

/// The engine store of the directory `path`: a [`SharedDir`] for the packs and
/// the values, and temporary files in `local/scratch` below it. The store has
/// the default hasher and tuning: the caller sets the hasher of the store
/// (`Store::hasher`) before it reads or writes an object. The front
/// ([`ChunkStore::open`]) and the store header (`slicefs-cli`, tag
/// `sys/format`) both open a directory with this. Every store of one
/// directory in a process shares one [`SharedDir`] ([`SharedDir::shared`]):
/// one bounded set of open pack files for the mount, its collector and its
/// views, and a pack that one of them removes is closed for all.
pub fn dir_store(path: &Path) -> Result<Store> {
    dir_store_with(path, FileSync::Full)
}

/// [`dir_store`] with the sync `sync` of the [`SharedDir`] (`FileSync::Skip`
/// only for a test in a temporary folder).
pub fn dir_store_with(path: &Path, sync: FileSync) -> Result<Store> {
    let shared = SharedDir::shared_with(path, sync).map_err(|e| map_err(e.into()))?;
    Ok(Store::new(shared.clone(), shared, path.join("local").join("scratch")))
}

impl ChunkStore {
    /// The store of a directory: packs and values below `dir`, temporary files
    /// in `local/scratch` below it unless `opts.scratch` is set.
    pub fn open(dir: &Path, opts: Options) -> Result<Self> {
        Self::open_tuned(dir, opts, |_| {})
    }

    /// [`ChunkStore::open`], with a change of the engine tuning (a smaller
    /// pack, for a test of memory). `tune` runs before the front sizes the
    /// tuning from the profile: a size that it changed stays, and the engine
    /// refuses a put that does not fit it.
    pub fn open_tuned(dir: &Path, opts: Options, tune: impl FnOnce(&mut Tuning)) -> Result<Self> {
        let mut store = dir_store(dir)?;
        if let Some(scratch) = &opts.scratch {
            store.scratch = scratch.clone();
        }
        tune(&mut store.t);
        Self::new(store, opts)
    }

    /// A store of a directory that is only read: a reader of every pack, and
    /// no lease. `opts.read_only` is set by this call.
    pub fn read_only_dir(dir: &Path, opts: Options) -> Result<Self> {
        Self::open(dir, Options { read_only: true, ..opts })
    }

    /// A front over a store. `opts.read_only` gives a reader of every pack.
    /// The zstd level, the hasher and the profile of `opts` replace those of
    /// the store. The sizes of the tuning follow the max chunk of the profile
    /// (`Tuning::for_chunk_max`): a size that the caller changed from the
    /// default stays, and the engine refuses a put that does not fit it.
    pub fn new(store: Store, opts: Options) -> Result<Self> {
        let mut store = Self::prepare(store, &opts)?;
        let engine = if opts.read_only {
            Engine::Read(Box::new(Reader::open_all(&store).map_err(map_err)?))
        } else {
            if !level_ok(opts.zstd_level) {
                return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "the zstd level is out of range")));
            }
            store.t.zstd_level = opts.zstd_level;
            Engine::Write(Box::new(RwLock::new(Some(Writer::open(&store).map_err(map_err)?))))
        };
        Ok(Self::made(engine, store, opts.hasher, opts.profile, opts.refs, None))
    }

    /// The store of a front: the scratch directory is there, the hasher is
    /// the one of `opts`, and the sizes of the tuning follow the max chunk of
    /// the profile (`Tuning::for_chunk_max`; a size that the caller changed
    /// from the default stays). `small_object_max` is the minimum chunk of the
    /// profile, at most `large_object_min`, when the caller left the default. The zstd level of `opts` is set too, when the
    /// front writes. A caller that opens a branch of its own
    /// (`BranchLog::open_with`) takes the store from here, so that the writer
    /// has the hash, the sizes and the level of the store, and then gives the
    /// same store to [`ChunkStore::on_branch`].
    pub fn prepare(mut store: Store, opts: &Options) -> Result<Store> {
        std::fs::create_dir_all(&store.scratch)?;
        store.hasher = opts.hasher;
        let (default, sized) = (Tuning::default(), Tuning::for_chunk_max(opts.profile.max()));
        if store.t.max_object == default.max_object {
            store.t.max_object = sized.max_object;
        }
        if store.t.pack_bytes == default.pack_bytes {
            store.t.pack_bytes = sized.pack_bytes;
        }
        // The small class holds the objects below the minimum chunk: small
        // files and the last short chunk of a file. A profile minimum can be
        // 1 MiB, so it is capped at the start of the large class.
        if store.t.small_object_max == default.small_object_max {
            store.t.small_object_max = (opts.profile.min() as usize).min(store.t.large_object_min);
        }
        if !opts.read_only {
            if !level_ok(opts.zstd_level) {
                return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "the zstd level is out of range")));
            }
            store.t.zstd_level = opts.zstd_level;
        }
        Ok(store)
    }

    /// A front over the writer of a branch. `store` is the one that
    /// [`ChunkStore::prepare`] gave and that the writer was opened with
    /// (`BranchLog::open_with`), so the hash, the sizes and the level agree.
    /// The writer keeps its level: [`ChunkStore::set_zstd_level`] does not
    /// open another writer for a branch.
    pub fn on_branch(store: Store, writer: Writer, opts: Options) -> Result<Self> {
        let engine = Engine::Write(Box::new(RwLock::new(Some(writer))));
        let mut me = Self::made(engine, store, opts.hasher, opts.profile, opts.refs, None);
        me.on_branch = true;
        Ok(me)
    }

    /// A front over a lean writer of tags (`Writer::open_lean`, R-1 of Phase
    /// 49): a lease and no branch, no journal, and no read of a pack table at
    /// the open. `snaps` are the snapshot objects in which the writer finds
    /// objects of every size (newest first; empty: none): the small ones in
    /// its dedup map, the others by a lookup in their location tables (D-9).
    /// The open reads them after the lease. The end of the work is one tag
    /// ([`ChunkStore::publish_snapshot_tag`]).
    pub fn open_lean(store: Store, snaps: &[storage::SnapName], opts: Options) -> Result<Self> {
        if opts.read_only {
            return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "a lean writer writes: the front is not read-only")));
        }
        let store = Self::prepare(store, &opts)?;
        let writer = Writer::open_lean(&store, snaps).map_err(map_err)?;
        let engine = Engine::Write(Box::new(RwLock::new(Some(writer))));
        Ok(Self::made(engine, store, opts.hasher, opts.profile, opts.refs, None))
    }

    /// A front that only reads a commit: the reader of a branch or of a tag
    /// (`Reader::open_branch`), no lease of its own. `store` is the one that
    /// [`ChunkStore::prepare`] gave.
    pub fn on_reader(store: Store, reader: Reader, opts: Options) -> Result<Self> {
        Ok(Self::made(Engine::Read(Box::new(reader)), store, opts.hasher, opts.profile, opts.refs, None))
    }

    /// A front that only reads: a reader of every pack, and no lease. The
    /// hasher and the profile are those of the store.
    pub fn read_only(store: Store, hasher: &'static dyn ObjectHasher, profile: ChunkProfile) -> Result<Self> {
        Self::new(store, Options { read_only: true, hasher, profile, ..Options::default() })
    }

    /// A front over a store in RAM. The caller keeps `mem`, so a test can set
    /// faults, or crash it and open a new front on the same `mem`. Temporary
    /// files are in a directory that goes with the front.
    pub fn on_mem(mem: Arc<MemShared>, opts: Options) -> Result<Self> {
        Self::on_mem_tuned(mem, opts, |_| {})
    }

    /// [`ChunkStore::on_mem`], with a change of the engine tuning (a small
    /// pack, so a test makes packs seal in the middle of a commit). `tune`
    /// runs before the front sizes the tuning from the profile, as in
    /// [`ChunkStore::open_tuned`].
    pub fn on_mem_tuned(mem: Arc<MemShared>, opts: Options, tune: impl FnOnce(&mut Tuning)) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let scratch = opts
            .scratch
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join(format!("slicefs-front-{}-{n}", std::process::id())));
        let owned = opts.scratch.is_none().then(|| scratch.clone());
        let mut store = Store::new(mem.clone(), mem, scratch);
        tune(&mut store.t);
        let mut me = Self::new(store, opts)?;
        me.owned_scratch = owned;
        Ok(me)
    }

    /// A hash-only front: each put gives the ID that a writer front with
    /// the hasher and the profile of `opts` gives (`opts.hasher.id(data)`;
    /// the kind does not change it), and refuses an object above the
    /// `max_object` that [`ChunkStore::prepare`] sizes from the profile, as a
    /// writer does. It takes no lease, opens no writer, makes no backend call
    /// and makes nothing under a store path. `keep` tells which objects stay
    /// readable: they are files in a directory of the front below
    /// `opts.scratch` (which the caller must give), removed when the front is
    /// dropped. `sync`, `close`, `renew` and `wait_for_upload_slots` do
    /// nothing; a publish or a commit is an error.
    pub fn hash_only(opts: Options, keep: Keep) -> Result<Self> {
        let Some(base) = &opts.scratch else {
            return Err(Error::Io(io::Error::new(io::ErrorKind::InvalidInput, "a hash-only chunk store needs a scratch directory")));
        };
        let front = HashOnly::new(base, keep)?;
        // `made` needs a store: an empty one in RAM, which gets no object.
        let mem = Arc::new(MemShared::new());
        let store = Self::prepare(Store::new(mem.clone(), mem, front.dir().to_path_buf()), &opts)?;
        Ok(Self::made(Engine::HashOnly(Box::new(front)), store, opts.hasher, opts.profile, opts.refs, None))
    }

    /// True for a front of [`ChunkStore::hash_only`].
    pub fn is_hash_only(&self) -> bool {
        matches!(self.engine, Engine::HashOnly(_))
    }

    /// A store in RAM, with a temporary directory that goes with it.
    pub fn in_memory() -> Result<Self> {
        Self::on_mem(Arc::new(MemShared::new()), Options::default())
    }

    fn made(
        engine: Engine,
        store: Store,
        hasher: &'static dyn ObjectHasher,
        profile: ChunkProfile,
        refs: Option<Arc<dyn storage_engine::Refs>>,
        owned_scratch: Option<PathBuf>,
    ) -> Self {
        let level = AtomicI32::new(store.t.zstd_level);
        ChunkStore {
            engine,
            store,
            failed: AtomicBool::new(false),
            keep_lease: AtomicBool::new(false),
            level,
            hasher,
            profile,
            refs,
            zero: OnceLock::new(),
            owned_scratch,
            on_branch: false,
            puts: AtomicU64::new(0),
            put_bytes: AtomicU64::new(0),
            logged_bytes: AtomicU64::new(0),
            reads: ReadCounters::default(),
        }
    }

    /// With `true`, the drop of this front does not close its writer: the
    /// lease of the branch stays in the store, as after a crash. A later
    /// open of the branch takes it at once when it proves the writer dead
    /// (the same machine and the same journal folder); any other open waits
    /// for the lease to expire, or needs `--force-takeover`. For a front that
    /// leaves a write log that the next mount must replay: a writer with
    /// another journal must not take the branch and commit first, because
    /// then the open sets the log aside and does not replay it (#846 review
    /// IN-05). `false` (the default) gives the lease back at the drop. A call
    /// of [`ChunkStore::close`] gives it back in both cases.
    pub fn keep_lease_at_drop(&self, keep: bool) {
        self.keep_lease.store(keep, Ordering::SeqCst);
    }

    /// The lease was lost: the front writes no more.
    pub fn is_failed(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    /// The error of an engine call. A lost lease also stops all later writes.
    fn fail(&self, e: storage_engine::Error) -> Error {
        if matches!(e, storage_engine::Error::LeaseLost) {
            self.failed.store(true, Ordering::SeqCst);
        }
        map_err(e)
    }

    /// Runs `f` with the writer. No lock but the read side of the slot is held
    /// by this call, so many threads put and read at the same time.
    fn with_writer<T>(&self, f: impl FnOnce(&Writer) -> storage_engine::Result<T>) -> Result<T> {
        let slot = match &self.engine {
            Engine::Write(slot) => slot,
            Engine::Read(_) => return Err(Error::Io(io::Error::other("the chunk store is open read-only"))),
            Engine::HashOnly(_) => return Err(Error::Io(io::Error::other(HASH_ONLY))),
        };
        let held = unlock(slot.read());
        let w = held.as_ref().ok_or_else(|| Error::Io(io::Error::other("the chunk store is closed")))?;
        f(w).map_err(|e| self.fail(e))
    }

    /// The error of a write when the front cannot write.
    fn check_write(&self) -> Result<()> {
        if matches!(self.engine, Engine::Read(_)) {
            return Err(Error::Io(io::Error::other("the chunk store is open read-only")));
        }
        match self.is_failed() {
            true => Err(Error::Io(io::Error::other(LOST))),
            false => Ok(()),
        }
    }

    /// Stores an object. It is durable after [`ChunkStore::sync`].
    pub fn put(&self, data: &[u8]) -> Result<ObjectId> {
        self.put_with(0, data, |w| w.put(data))
    }

    pub(crate) fn put_chunks(&self, block: Arc<Vec<u8>>, ranges: &[std::ops::Range<usize>]) -> Result<Vec<ObjectId>> {
        if !matches!(&self.engine, Engine::Write(_)) {
            return ranges.iter().map(|r| self.put(&block[r.clone()])).collect();
        }
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        crate::note_progress();
        let ids = self.with_writer(|w| w.put_chunks(block, ranges))?;
        self.puts.fetch_add(ids.len() as u64, Ordering::Relaxed);
        self.put_bytes.fetch_add(ranges.iter().map(|r| r.len() as u64).sum(), Ordering::Relaxed);
        crate::note_progress();
        Ok(ids)
    }

    /// Stores an object of `kind`, and records its links. Kind 0 is a plain
    /// [`ChunkStore::put`]. For each other kind the links are
    /// `refs.refs(kind, data)`, with the `Refs` that the front got at open (the
    /// same object that the collector uses), and the engine records them
    /// (`Writer::put_node`): each link must be in the store already. Without
    /// `Options::refs` a kind other than 0 is an error. A kind that the
    /// `Refs` does not know is `Corrupt`.
    ///
    /// Cost over `put`: one parse of the bytes, and one lookup in the index
    /// for each link.
    pub fn put_kind(&self, kind: u8, data: &[u8]) -> Result<ObjectId> {
        if kind == 0 {
            return self.put(data);
        }
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        if data.len() > self.store.t.max_object {
            return Err(Error::TooLarge(data.len()));
        }
        let Some(refs) = &self.refs else {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("an object of kind {kind} needs the Refs of the store, and the front was opened with none"),
            )));
        };
        // The parse is of the bytes of this call, so it runs before the
        // writer and holds no lock.
        let links = refs.refs(kind, data).map_err(map_err)?;
        self.put_with(kind, data, |w| w.put_node(data, &links))
    }

    /// What `put` and `put_kind` share: the checks, `write` (on a hash-only
    /// front: the ID, and the kept object of `kind`), and the counters.
    fn put_with(&self, kind: u8, data: &[u8], write: impl FnOnce(&Writer) -> storage_engine::Result<ObjectId>) -> Result<ObjectId> {
        assert_none_at_least(Rank::Store);
        crate::note_progress();
        self.check_write()?;
        if data.len() > self.store.t.max_object {
            return Err(Error::TooLarge(data.len()));
        }
        let id = match &self.engine {
            Engine::HashOnly(h) => {
                let id = self.store.object_id(data);
                h.put(&id, kind, data)?;
                id
            }
            _ => self.with_writer(write)?,
        };
        self.puts.fetch_add(1, Ordering::Relaxed);
        self.put_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        Ok(id)
    }

    /// A put that never waits for a free upload slot
    /// (`storage_engine::Writer::try_put`), with the checks and the counts of
    /// [`ChunkStore::put`]. The counts move only when the object is stored. A
    /// hash-only front keeps the object as `put` does and gives `Stored`.
    pub(crate) fn try_put(&self, data: &[u8]) -> Result<Put> {
        assert_none_at_least(Rank::Store);
        crate::note_progress();
        self.check_write()?;
        if data.len() > self.store.t.max_object {
            return Err(Error::TooLarge(data.len()));
        }
        let got = match &self.engine {
            Engine::HashOnly(h) => {
                let id = self.store.object_id(data);
                h.put(&id, 0, data)?;
                Put::Stored(id)
            }
            _ => self.with_writer(|w| w.try_put(data))?,
        };
        if matches!(got, Put::Stored(_)) {
            self.puts.fetch_add(1, Ordering::Relaxed);
            self.put_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        }
        Ok(got)
    }

    /// The event count of the slot wait of the writer
    /// (`storage_engine::Writer::slot_events`). 0 on a front with no
    /// writer that uploads (read-only, hash-only).
    pub(crate) fn slot_events(&self) -> Result<u64> {
        if !matches!(self.engine, Engine::Write(_)) {
            return Ok(0);
        }
        self.with_writer(|w| Ok(w.slot_events()))
    }

    /// Waits until an upload slot of the kind `large` is free
    /// (`storage_engine::Writer::wait_slot_free`). No wait on a front with
    /// no writer that uploads: its put gives the answer.
    pub(crate) fn wait_slot_free(&self, large: bool, wait: &mut SlotWait) -> Result<()> {
        if !matches!(self.engine, Engine::Write(_)) {
            return Ok(());
        }
        self.with_writer(|w| w.wait_slot_free(large, wait))
    }

    /// Waits until an upload slot of the kind `large` is free, or the event
    /// count is no longer `seen` (`storage_engine::Writer::wait_slot_event`).
    /// No wait on a front with no writer that uploads.
    pub(crate) fn wait_slot_event(&self, seen: u64, large: bool, wait: &mut SlotWait) -> Result<()> {
        if !matches!(self.engine, Engine::Write(_)) {
            return Ok(());
        }
        self.with_writer(|w| w.wait_slot_event(seen, large, wait))
    }

    /// Publishes a tag for `root` of `kind`, with an empty note. A tag is made
    /// one time. The commit covers each object that this front put before, so
    /// a tag and a collector keep them. A name that is taken is an error.
    pub fn publish_tag(&self, tag: &str, root: ObjectId, kind: u8) -> Result<()> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        self.with_writer(|w| w.publish(tag, root, kind, &[]))?;
        Ok(())
    }

    /// Publishes the tag `tag` for `root` of `kind` with a snapshot metadata
    /// object (D-16), from the objects that this front put: the end of a seed
    /// into a store with data (R-1 of Phase 49). Objects first, as in
    /// [`ChunkStore::commit_branch`]. A tag is made one time. A name that is
    /// taken is an `Io` error of kind `AlreadyExists`. It needs the `Refs` of
    /// the front (`Options::refs`). No lock of the store may be held.
    pub fn publish_snapshot_tag(&self, tag: &str, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        let Some(refs) = self.refs.clone() else {
            return Err(Error::Io(io::Error::other("a snapshot object needs the Refs of the front")));
        };
        let mut taken = false;
        let made = self.with_writer(|w| {
            w.flush()?;
            let made = w.publish_with_snapshot(tag, root, kind, note, &*refs);
            taken = matches!(made, Err(storage_engine::Error::NameTaken));
            made
        });
        match made {
            Err(Error::Io(e)) if taken => Err(Error::Io(io::Error::new(io::ErrorKind::AlreadyExists, e.to_string()))),
            made => made,
        }
    }

    /// Commits `root` to the branch of this front. Objects first: the front
    /// makes everything that it put durable (`Writer::flush`), then
    /// `BranchLog::commit` moves the head of the branch. The commit covers the
    /// records of the journal up to `last` (`None`: no more than before), and
    /// later records stay for replay. No lock of the store may be held.
    pub fn commit_branch(&self, log: &BranchLog, root: ObjectId, kind: u8, note: &[u8], last: Option<Lsn>) -> Result<Commit> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        self.with_writer(|w| {
            w.flush()?;
            log.commit(w, root, kind, note, last)
        })
    }

    /// [`ChunkStore::commit_branch`] with a snapshot metadata object, for the
    /// end of a seed (D-16): the commit names one object with every tree node
    /// and the place of every packed object it reaches. It needs the `Refs`
    /// of the front (`Options::refs`).
    pub fn commit_branch_with_snapshot(&self, log: &BranchLog, root: ObjectId, kind: u8, note: &[u8], last: Option<Lsn>) -> Result<Commit> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        let Some(refs) = self.refs.clone() else {
            return Err(Error::Io(io::Error::other("a snapshot object needs the Refs of the front")));
        };
        self.with_writer(|w| {
            w.flush()?;
            log.commit_with_snapshot(w, root, kind, note, last, &*refs)
        })
    }

    /// Commits `root` to the branch of this front with no journal: for a
    /// branch that a command made (`Writer::open_branch_new`) and that has no
    /// write log. Objects first, as in [`ChunkStore::commit_branch`]. No lock
    /// of the store may be held.
    pub fn commit_plain(&self, root: ObjectId, kind: u8, note: &[u8]) -> Result<Commit> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        self.with_writer(|w| {
            w.flush()?;
            w.commit(root, kind, note)
        })
    }

    /// The head of the branch that this front writes: the commit that the
    /// last open or commit gave. `None` for a front that has no branch, or a
    /// branch with no commit.
    pub fn branch_head(&self) -> Option<Commit> {
        let Engine::Write(slot) = &self.engine else {
            return None;
        };
        unlock(slot.read()).as_ref().and_then(Writer::head)
    }

    /// What this front has put since it was made. The engine does not tell a
    /// new object from a dedup hit, so a repeated object counts again.
    pub fn put_counts(&self) -> PutCounts {
        PutCounts { puts: self.puts.load(Ordering::Relaxed), bytes: self.put_bytes.load(Ordering::Relaxed) }
    }

    /// The work of the file READs of this front (test counters).
    #[doc(hidden)]
    pub fn read_counters(&self) -> ReadCounts {
        self.reads.get()
    }

    /// Adds the work of one READ to [`ChunkStore::read_counters`].
    pub(crate) fn note_read(&self, c: &ReadCounts) {
        self.reads.add(c);
    }

    /// Whether a GC runs on this front. The front has none: the collector of
    /// the engine (`storage_engine::collect`, run by `slicefs gc` and by the
    /// mount thread) is safe beside the front by the leases and the holds of the
    /// engine, so it needs no state here. The state is always the same.
    pub fn gc_state(&self) -> GcState {
        GcState { active: false, begun: 0 }
    }

    /// The bytes of `id`. Errors: `Missing`, `Corrupt` (a changed byte),
    /// `UnknownHash` (a tag of another hash), `Io` (the backend fails).
    pub fn read(&self, id: &ObjectId) -> Result<Vec<u8>> {
        assert_none_at_least(Rank::Store);
        crate::note_progress();
        hasher_by_tag(id.tag()).ok_or(Error::UnknownHash(*id))?;
        match &self.engine {
            Engine::Write(_) => self.with_writer(|w| w.get(id)),
            Engine::Read(r) => r.get(id).map_err(read_err),
            Engine::HashOnly(h) => h.read(id),
        }
    }

    /// The bytes of `ids` in one batch, in pooled buffers of the store, in
    /// the order of the ids: near objects of one pack are one read of at most
    /// `limit` stored bytes. The batch reads and holds the stored bytes of
    /// its objects plus at most `read_gap` (64 KiB) of bytes between them, and
    /// the decoded bytes of its compressed objects. The caller bounds the
    /// bytes of the batch with `ids`. Errors as [`ChunkStore::read`].
    pub fn read_many_into(&self, ids: &[ObjectId], limit: u64) -> Result<storage_engine::Fetched> {
        assert_none_at_least(Rank::Store);
        crate::note_progress();
        for id in ids {
            hasher_by_tag(id.tag()).ok_or(Error::UnknownHash(*id))?;
        }
        match &self.engine {
            Engine::Write(_) => self.with_writer(|w| w.get_many_into(ids, limit)),
            Engine::Read(r) => r.get_many_into(ids, limit).map_err(read_err),
            Engine::HashOnly(_) => Err(Error::Io(io::Error::other(HASH_ONLY_BATCH))),
        }
    }

    /// The bytes of `id`, or `None` when there is an error of any kind.
    pub fn get(&self, id: &ObjectId) -> Option<Vec<u8>> {
        assert_none_at_least(Rank::Store);
        self.read(id).ok()
    }

    /// True when the store has `id`. An error is an error, not "no". A writer
    /// looks at its own objects and at the tables of the packs: no read of the
    /// backend. A reader reads the object.
    pub fn try_contains(&self, id: &ObjectId) -> Result<bool> {
        assert_none_at_least(Rank::Store);
        match &self.engine {
            Engine::Write(_) => self.with_writer(|w| w.contains(id)),
            Engine::Read(r) => match r.get(id) {
                Ok(_) => Ok(true),
                Err(storage_engine::Error::Missing(_)) => Ok(false),
                Err(e) => Err(read_err(e)),
            },
            Engine::HashOnly(h) => Ok(h.contains(id)),
        }
    }

    /// True when the store has `id`, and false also on an error.
    pub fn contains(&self, id: &ObjectId) -> bool {
        assert_none_at_least(Rank::Store);
        matches!(self.try_contains(id), Ok(true))
    }

    /// The length of the object, or `None` when it is not there or on an
    /// error. This is the length of the object, not of its stored (compressed)
    /// form: the engine does not tell that.
    pub fn stored_len(&self, id: &ObjectId) -> Option<u32> {
        assert_none_at_least(Rank::Store);
        self.read(id).ok().map(|b| b.len() as u32)
    }

    /// After Ok each earlier put is in a durable pack. The wait for uploads
    /// gives the busy error (see [`crate::is_store_busy`]) when no pack upload
    /// of the store ends for the stall limit (`Tuning::slot_stall`), and the
    /// error of a lost lease when the lease is lost. A slow store that makes
    /// progress does not fail. A busy sync drops nothing: a later sync makes
    /// the same objects durable. In a mount daemon
    /// (`LOG_SYNCS`) each sync prints one `[pack]` line on stderr: the
    /// bytes that were put since the last one and its duration (#108: match
    /// slow writes to their cause).
    pub fn sync(&self) -> Result<()> {
        assert_none_at_least(Rank::Store);
        self.check_write()?;
        if self.is_hash_only() {
            return Ok(());
        }
        let start = std::time::Instant::now();
        let done = self.with_writer(|w| w.flush());
        if crate::LOG_SYNCS.load(Ordering::Relaxed) {
            let now = self.put_bytes.load(Ordering::Relaxed);
            let bytes = now.saturating_sub(self.logged_bytes.swap(now, Ordering::Relaxed));
            let how = if done.is_ok() { "" } else { " (failed)" };
            crate::log(&format!("sync of {bytes} bytes took {} ms{how}", start.elapsed().as_millis()));
        }
        done
    }

    /// From now on, this front is a batch writer, such as a seed with many
    /// workers (`storage_engine::Writer::wait_for_slots`): a full set of
    /// upload slots is backpressure. A put waits while uploads of the store
    /// end. It gives the busy error only when no upload of the store ends for
    /// the stall limit (`Tuning::slot_stall`). An error on a front that
    /// cannot write.
    pub fn wait_for_upload_slots(&self) -> Result<()> {
        if self.is_hash_only() {
            return Ok(());
        }
        self.with_writer(|w| {
            w.wait_for_slots();
            Ok(())
        })
    }

    /// The counts of the base lookup of a lean writer (D-9 of Phase 49): the
    /// reads of its base snapshot objects from the backend (on S3, GETs),
    /// the bases that did not read, and the lookups that found a pack.
    /// `None` for a front that is not a lean writer, or that is closed.
    pub fn base_counts(&self) -> Option<storage_engine::dedup::BaseCounts> {
        self.with_writer(|w| Ok(w.base_lookup().map(storage_engine::dedup::BaseLookup::counts))).ok().flatten()
    }

    /// The puts of the writer that handed back in the wait for a free upload
    /// slot (see `storage_engine::HandBack`), for tests. 0 for a front with
    /// no writer (read-only, hash-only, closed).
    #[doc(hidden)]
    pub fn slot_yields(&self) -> u64 {
        self.with_writer(|w| Ok(w.slot_yields())).unwrap_or(0)
    }

    /// True when a slot reservation of the kind `large` is registered in the
    /// writer (see `storage_engine::SlotReservation`), for tests. False for a
    /// front with no writer.
    #[doc(hidden)]
    pub fn slot_reserved(&self, large: bool) -> bool {
        self.with_writer(|w| Ok(w.slot_reserved(large))).unwrap_or(false)
    }

    /// Sets the most real time that one slice of the slot wait of the
    /// writer blocks (`storage_engine::Writer::set_slot_wake`), for tests
    /// that prove a wake by its notify: with a long cap, a waiter that gets
    /// no notify does not look again in time. An error on a front with no
    /// writer.
    #[doc(hidden)]
    pub fn set_slot_wake(&self, cap: std::time::Duration) -> Result<()> {
        self.with_writer(|w| {
            w.set_slot_wake(cap);
            Ok(())
        })
    }

    /// Renews the lease of the writer, or the hold of a reader. Call it at a
    /// fixed time. A lost lease is an error, and stops all later writes.
    pub fn renew(&self) -> Result<()> {
        assert_none_at_least(Rank::Store);
        // A front over a reader renews the hold of its commit.
        match &self.engine {
            Engine::Read(r) => return r.renew().map_err(|e| self.fail(e)),
            // A hash-only front has no lease and no hold.
            Engine::HashOnly(_) => return Ok(()),
            Engine::Write(_) => {}
        }
        self.check_write()?;
        self.with_writer(|w| w.renew())
    }

    /// The counter of the collector round that runs now on the store of this
    /// writer, `None` when no round runs ([`storage_engine::Writer::collector_seq`]).
    /// `None` for a front over a reader or a hash-only front: they have no
    /// writer lease that a round waits for.
    pub fn collector_seq(&self) -> Result<Option<u64>> {
        assert_none_at_least(Rank::Store);
        match &self.engine {
            Engine::Write(_) => self.with_writer(|w| w.collector_seq()),
            Engine::Read(_) | Engine::HashOnly(_) => Ok(None),
        }
    }

    /// Makes the objects durable and gives the lease back. Calls again are
    /// Ok. After this the front gives an error for each call that needs the
    /// writer. Before the flush, it wakes each put that waits for a free
    /// upload slot: such a put ends with an error, so `close` does not wait
    /// behind it. When the flush fails, the front stays usable: puts wait
    /// for slots again.
    ///
    /// The flush gives the busy error (see [`crate::is_store_busy`]) when no
    /// pack upload of the store ends for the stall limit
    /// (`Tuning::slot_stall`). A busy close also leaves the front usable, and
    /// it drops nothing: a later `close` or `sync` makes the objects durable.
    ///
    /// The limit of this bound: after its flush, the close waits for each
    /// upload thread of the writer to end the upload that it runs. A backend
    /// call that never returns keeps that wait. The stall limit bounds the
    /// waits for uploads to end; it does not bound one backend call that
    /// hangs.
    pub fn close(&self) -> Result<()> {
        assert_none_at_least(Rank::Store);
        let slot = match &self.engine {
            Engine::Write(slot) => slot,
            // A front over a reader gives its hold back; reads go on.
            Engine::Read(r) => return r.release().map_err(map_err),
            // A hash-only front has nothing to make durable; reads go on.
            Engine::HashOnly(_) => return Ok(()),
        };
        // The flush runs with the writer still in its slot: when it fails, the
        // buffered objects stay, and a later call can make them durable.
        {
            let held = unlock(slot.read());
            let Some(w) = held.as_ref() else {
                return Ok(());
            };
            w.set_closing(true);
            if !self.is_failed() {
                if let Err(e) = w.flush() {
                    w.set_closing(false);
                    return Err(self.fail(e));
                }
            }
        }
        let Some(w) = unlock(slot.write()).take() else {
            return Ok(());
        };
        w.close().map_err(|e| self.fail(e))
    }

    /// The hasher of new objects: the hash of the store.
    pub fn hasher(&self) -> &'static dyn ObjectHasher {
        self.hasher
    }

    /// The chunk profile of the store.
    pub fn profile(&self) -> ChunkProfile {
        self.profile
    }

    /// The tuning of the engine store of this front.
    pub fn tuning(&self) -> &Tuning {
        &self.store.t
    }

    /// The clock of the engine store of this front: for a store that was opened
    /// through an `App`, the clock of the `App`. The mount threads read it, so
    /// that a clock that a test moves reaches each of their waits.
    pub fn clock(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.store.clock)
    }

    /// The zstd contexts of the engine store of this front: for a store that
    /// was opened through an `App`, the codecs of the `App`.
    pub fn codecs(&self) -> Arc<storage_engine::Codecs> {
        Arc::clone(&self.store.codecs)
    }

    /// The read buffers of the engine store of this front: for a store that
    /// was opened through an `App`, the buffers of the `App`.
    pub fn buffers(&self) -> Arc<storage_engine::Buffers> {
        Arc::clone(&self.store.buffers)
    }

    /// The busy-source counters of the engine store of this front: for a store
    /// that was opened through an `App`, the counters of the `App`.
    pub fn busy_counters(&self) -> Arc<storage_engine::BusyCounters> {
        Arc::clone(&self.store.busy)
    }

    /// The progress count of the engine store of this front: +1 at each end
    /// of a pack upload, ok or error. It takes no lock and no slot lock, so
    /// a `Stall` user does not block behind `close` or `set_zstd_level`. It is
    /// the same for each kind of engine. It is not the pool-job count of
    /// `with_progress`.
    pub fn progress(&self) -> u64 {
        self.store.progress.load(Ordering::Acquire)
    }

    /// The activity count of the engine store of this front
    /// (`storage_engine::Store::activity`, plan 71-18): the pack writes that
    /// returned plus the counted upload ends. It takes no lock.
    #[doc(hidden)]
    pub fn activity(&self) -> u64 {
        self.store.activity()
    }

    /// A wait of a caller gave up busy: the activity count `seen` did not
    /// change for its whole stall limit (plan 71-18). A later wait for an
    /// upload of the store that starts with that count ends busy at once
    /// (see `storage_engine::Store::note_give_up`).
    #[doc(hidden)]
    pub fn note_give_up(&self, seen: u64) {
        self.store.note_give_up(seen);
    }

    /// True when a wait that read the activity count `seen`
    /// ([`ChunkStore::activity`]) starts in the state of an earlier give-up
    /// of this store (plan 71-18; `storage_engine::Store::in_give_up_at`).
    #[doc(hidden)]
    pub fn in_give_up_at(&self, seen: u64) -> bool {
        self.store.in_give_up_at(seen)
    }

    /// True when the store made no progress since a wait on it gave up busy
    /// (plan 71-18): a new wait for an upload now ends busy at once.
    #[doc(hidden)]
    pub fn in_give_up(&self) -> bool {
        self.in_give_up_at(self.activity())
    }

    /// The stop flag of the engine store of this front: for a store that an
    /// `App` opened, the process flag of the `App` and the own flag of this
    /// store.
    pub fn stop_flag(&self) -> storage_engine::StopFlag {
        self.store.stop.clone()
    }

    /// A run of zeros of the largest chunk of the profile, and its ID for the
    /// hasher of the store. No lookup and no read: one buffer for the front.
    pub fn zero_chunk(&self) -> &(Vec<ObjectId>, Vec<u8>) {
        self.zero.get_or_init(|| {
            let z = vec![0u8; self.profile.max() as usize];
            (vec![self.hasher.id(&z)], z)
        })
    }

    /// Sets the zstd level of the objects that are put after this call. The
    /// engine reads the level of its tuning only, so the front makes the
    /// objects durable, gets a new writer with the new level, and gives the
    /// old one back. The same level as now does nothing. A level that zstd does
    /// not know, or an error, keeps the old writer.
    pub fn set_zstd_level(&self, level: i32) {
        assert_none_at_least(Rank::Store);
        let Engine::Write(slot) = &self.engine else {
            return;
        };
        if !level_ok(level) || self.is_failed() {
            tracing::warn!(level, "the zstd level is not set");
            return;
        }
        if self.on_branch {
            // A branch writer cannot be opened again with another level
            // (that would take the lease again): its level is the one of its
            // open, which the caller gave to `prepare`.
            if self.level.load(Ordering::SeqCst) != level {
                tracing::warn!(level, "the zstd level of a branch is the one of its open; it is not changed");
            }
            return;
        }
        let mut held = unlock(slot.write());
        let Some(old) = held.as_ref() else {
            return;
        };
        if self.level.load(Ordering::SeqCst) == level {
            return;
        }
        let mut store = self.store.clone();
        store.t.zstd_level = level;
        let next = old.flush().and_then(|()| Writer::open(&store));
        match next {
            Ok(new) => {
                self.level.store(level, Ordering::SeqCst);
                if let Some(old) = held.replace(new) {
                    if let Err(e) = old.close() {
                        tracing::warn!(error = %e, "the old writer did not close");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "the zstd level is not set"),
        }
    }

    /// An empty external sorter of `N`-byte records. Its files are in
    /// `gc` in the scratch directory, and go when it is dropped.
    pub fn gc_sorter<const N: usize>(&self, name: &'static str) -> Result<extsort::Sorter<N>> {
        assert_none_at_least(Rank::Store);
        let tmp = Arc::new(extsort::TmpDir::new(&self.store.scratch.join("gc"))?);
        let cfg = extsort::SortCfg { chunk_records: extsort::SORT_CHUNK_BYTES / ID_LEN, fan_in: extsort::MERGE_FAN_IN };
        Ok(extsort::Sorter::new(tmp, name, cfg))
    }
}

impl Drop for ChunkStore {
    fn drop(&mut self) {
        // The lease must not stay until it expires, unless the caller keeps
        // it on purpose (a write log for the next mount).
        match &self.engine {
            Engine::Write(slot) => {
                if let Some(w) = unlock(slot.write()).take() {
                    if !self.is_failed() && !self.keep_lease.load(Ordering::SeqCst) {
                        let _ = w.close();
                    }
                }
            }
            Engine::Read(r) => {
                let _ = r.release();
            }
            // Its kept objects go with it (the `Drop` of `Kept`).
            Engine::HashOnly(_) => {}
        }
        if let Some(dir) = &self.owned_scratch {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::{FileReader, FileWriter};
    use std::sync::mpsc;
    use std::time::Duration;
    use storage::SharedPacks;
    use storage_engine::{Clock, ManualClock, Table, read_table};

    const KIB: usize = 1 << 10;
    const MIB: usize = 1 << 20;

    /// IN-04 of the Phase 70 review: the text of a busy put tells the two
    /// exits of the slot wait. The stall exit says that no upload ended for
    /// the stall limit (the put may have waited longer); the hand-back exit
    /// (the thread is in a hand-back scope of that time) says how long the
    /// put waited. A stall exit inside a scope with another hand-back keeps
    /// the stall text. Each one is a busy error.
    #[test]
    fn the_busy_text_tells_the_stall_from_the_hand_back() {
        use storage_engine::{Error as E, HandBack};
        let text = |e: &Error| {
            assert!(crate::is_store_busy(e), "not a busy error: {e}");
            e.to_string()
        };
        let stall = text(&map_err(E::Busy(Duration::from_secs(60))));
        assert!(stall.contains("no pack upload of the store ended for 60 s"), "{stall}");
        assert!(!stall.contains("waited"), "{stall}");
        let (hand, stall_in_scope) = {
            let _scope = HandBack::enter(Some(Duration::from_secs(10)));
            (text(&map_err(E::Busy(Duration::from_secs(10)))), text(&map_err(E::Busy(Duration::from_secs(60)))))
        };
        assert!(hand.contains("the chunk store waited 10 s for a free upload slot of a pack"), "{hand}");
        assert!(stall_in_scope.contains("no pack upload of the store ended for 60 s"), "{stall_in_scope}");
        let short = text(&map_err(E::Busy(Duration::from_millis(150))));
        assert!(short.contains("ended for 150 ms"), "{short}");
        crate::take_store_busy();
    }

    /// A real-time watchdog: the process aborts when the test has not dropped
    /// the returned sender after `limit`, so a hang fails CI and does not
    /// block it.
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

    /// A store in RAM on a `ManualClock`, with a scratch directory of the test.
    fn mem_store(m: &Arc<MemShared>, scratch: &Path) -> Store {
        let mut s = Store::new(m.clone(), m.clone(), scratch.to_path_buf());
        let c: Arc<dyn Clock> = ManualClock::new();
        s.clock = c;
        s
    }

    /// `n` xorshift64 bytes from the start state `seed`.
    fn xorshift(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    /// No links: each object is a leaf.
    struct NoLinks;

    impl storage_engine::Refs for NoLinks {
        fn refs(&self, _kind: u8, _data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
            Ok(Vec::new())
        }
    }

    /// #846 review IN-05: the drop of a front on a branch gives the lease of
    /// the branch back, and `keep_lease_at_drop(true)` keeps it in the store,
    /// as a crash does. `close` gives it back also then.
    #[test]
    fn a_front_that_keeps_its_lease_does_not_give_it_back_at_the_drop() {
        let _dog = watchdog("a_front_that_keeps_its_lease_does_not_give_it_back_at_the_drop", Duration::from_secs(120));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let s = mem_store(&m, dir.path());
        let front = |name: &str| ChunkStore::on_branch(s.clone(), Writer::open_branch(&s, name, &mut |_, _| Ok(())).unwrap(), Options::default()).unwrap();
        let cs = front("given");
        cs.put(b"given").unwrap();
        drop(cs);
        assert!(!s.branch_leased("given").unwrap(), "the drop gives the lease back");
        let cs = front("kept");
        cs.put(b"kept").unwrap();
        cs.keep_lease_at_drop(true);
        drop(cs);
        assert!(s.branch_leased("kept").unwrap(), "a front that keeps its lease leaves it in the store at the drop");
        let cs = front("closed");
        cs.keep_lease_at_drop(true);
        cs.close().unwrap();
        drop(cs);
        assert!(!s.branch_leased("closed").unwrap(), "close gives the lease back");
        let cs = front("again");
        cs.keep_lease_at_drop(true);
        cs.keep_lease_at_drop(false);
        drop(cs);
        assert!(!s.branch_leased("again").unwrap(), "false gives the default back");
    }

    /// D-9 of Phase 49: a lean front finds a chunk of 1 MiB (a pack of its
    /// own) in its base snapshot, stores no copy, and gives the counts of the
    /// lookup; another front gives none.
    #[test]
    fn a_lean_front_counts_its_base_lookups() {
        let _dog = watchdog("a_lean_front_counts_its_base_lookups", Duration::from_secs(120));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let s = mem_store(&m, dir.path());
        let big = xorshift(MIB, 0x5eed);
        let w = Writer::open(&s).unwrap();
        let id = w.put(&big).unwrap();
        let base = w.publish_with_snapshot("base", id, 0, b"", &NoLinks).unwrap().snap.expect("a snapshot object");
        w.close().unwrap();
        let packs = || {
            let mut n = 0;
            m.each(&mut |_| {
                n += 1;
                Ok(())
            })
            .unwrap();
            n
        };
        let before = packs();

        let cs = ChunkStore::open_lean(s.clone(), &[base], Options::default()).unwrap();
        assert_eq!(cs.put(&big).unwrap(), id);
        let counts = cs.base_counts().expect("a lean front has counts");
        assert_eq!(counts, storage_engine::dedup::BaseCounts { reads: 1, unread: 0, found: 1 });
        cs.close().unwrap();
        assert_eq!(packs(), before, "the chunk is not stored again");

        let plain = ChunkStore::new(s, Options::default()).unwrap();
        assert_eq!(plain.base_counts(), None, "a front that is not lean has no base lookup");
        plain.close().unwrap();
    }

    #[test]
    fn prepare_sets_the_small_class_from_the_profile_minimum() {
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let opts = |min, avg, max| Options {
            profile: ChunkProfile::new(min, avg, max).unwrap(),
            ..Options::default()
        };
        let prepared = |t: Tuning, o: &Options| ChunkStore::prepare(Store { t, ..mem_store(&m, dir.path()) }, o).unwrap().t;

        // The default: the profile minimum.
        let t = prepared(Tuning::default(), &opts(16 << 10, 64 << 10, 256 << 10));
        assert_eq!(t.small_object_max, 16 * KIB);
        assert_eq!(prepared(Tuning::default(), &Options::default()).small_object_max, 4 * KIB);
        // A minimum of 1 MiB is capped at the start of the large class.
        let capped = Tuning { large_object_min: 512 * KIB, ..Tuning::default() };
        assert_eq!(prepared(capped, &opts(1 << 20, 2 << 20, 4 << 20)).small_object_max, 512 * KIB);
        // A value of the caller stays.
        let own = Tuning { small_object_max: 777, ..Tuning::default() };
        assert_eq!(prepared(own, &opts(16 << 10, 64 << 10, 256 << 10)).small_object_max, 777);
    }

    /// A profile of 1/2/4 MiB: each chunk of 1 MiB or more is a pack of its
    /// own, the last short chunk is in a small pack, and the file reads back.
    #[test]
    fn a_large_chunk_profile_puts_and_reads() {
        let _dog = watchdog("a_large_chunk_profile_puts_and_reads", Duration::from_secs(300));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let profile = ChunkProfile::new(1 << 20, 2 << 20, 4 << 20).unwrap();
        let opts = Options { profile, scratch: Some(dir.path().to_path_buf()), ..Options::default() };

        // About 9 MiB, cut 300 KiB after a chunk end, so the last chunk is
        // short. A prefix that ends after a cut has the same cuts before it.
        let full = xorshift(12 * MIB, 0x4809_c0de_5eed_0001);
        let cut = profile.ranges(&full).iter().map(|r| r.end).filter(|e| *e <= 9 * MIB - 300 * KIB).max().unwrap();
        let data = &full[..cut + 300 * KIB];
        let chunks = profile.ranges(data);
        assert!(chunks.len() >= 3, "{} chunks", chunks.len());
        assert_eq!(chunks.last().unwrap().len(), 300 * KIB);

        let s = ChunkStore::new(mem_store(&m, dir.path()), opts.clone()).unwrap();
        let t = s.tuning();
        assert_eq!((t.small_object_max, t.large_object_min), (MIB, MIB));
        let mut f = FileWriter::new();
        f.write(&s, data).unwrap();
        let key = f.finish(&s).unwrap();
        s.sync().unwrap();
        s.close().unwrap();

        let mut tables: Vec<Table> = Vec::new();
        let mut names = Vec::new();
        m.each(&mut |l| {
            names.push(l.name);
            Ok(())
        })
        .unwrap();
        for n in names {
            tables.push(read_table(&*m, n).unwrap());
        }
        let pack_of = |id: &ObjectId| tables.iter().find(|t| t.entries.iter().any(|(o, _)| o == id)).unwrap();
        for r in &chunks {
            let id = opts.hasher.id(&data[r.clone()]);
            let t = pack_of(&id);
            if r.len() >= MIB {
                assert_eq!(t.entries.len(), 1, "a chunk of {} bytes is a pack of its own", r.len());
            } else {
                assert!(t.entries.iter().all(|(_, l)| (l.raw as usize) < MIB), "the short chunk is in a small pack");
                assert!(t.entries.iter().all(|(o, _)| *o != key), "the node is not in the small pack");
            }
        }

        let r = ChunkStore::new(mem_store(&m, dir.path()), Options { read_only: true, ..opts }).unwrap();
        let mut back = FileReader::open(&r, key).unwrap();
        assert_eq!(back.read(&r, 0, data.len()).unwrap(), data);
    }

    /// One batch through both engines gives the bytes of `read` for each id,
    /// in the order of the ids; an id of a hash that this build does not know
    /// is `UnknownHash`.
    #[test]
    fn chunk_store_read_many_into_matches_read() {
        let _dog = watchdog("chunk_store_read_many_into_matches_read", Duration::from_secs(120));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let opts = Options { scratch: Some(dir.path().join("w")), ..Options::default() };
        let w = ChunkStore::on_mem(m.clone(), opts).unwrap();
        let datas: Vec<Vec<u8>> = (0..12u64)
            .map(|k| match k % 3 {
                0 => xorshift(8 * KIB, k + 1),
                1 => b"compressible text ".repeat(400 + k as usize),
                _ => xorshift(100, k + 1),
            })
            .collect();
        let mut ids: Vec<ObjectId> = datas.iter().map(|d| w.put(d).unwrap()).collect();
        w.sync().unwrap();
        // One more in the open pack of the writer, and a repeated id.
        ids.push(w.put(b"not synced").unwrap());
        ids.push(ids[0]);
        let r = ChunkStore::read_only(mem_store(&m, &dir.path().join("r")), w.hasher, w.profile).unwrap();
        let synced = &ids[..12];
        for (front, ids) in [(&w, &ids[..]), (&r, synced)] {
            let f = front.read_many_into(ids, 1 << 20).unwrap();
            assert_eq!(f.len(), ids.len());
            for (k, id) in ids.iter().enumerate() {
                assert_eq!(f.bytes(k), &front.read(id).unwrap()[..], "id {k}");
            }
            let other = ObjectId([0xEE; ID_LEN]);
            assert!(hasher_by_tag(other.tag()).is_none(), "a tag that no hasher has");
            let e = front.read_many_into(&[ids[0], other], 1 << 20).unwrap_err();
            assert!(matches!(e, Error::UnknownHash(x) if x == other), "{e}");
        }
    }

    /// STALL-01: the progress count is on the `Store`, so a new writer (the
    /// writer is replaced when the zstd level changes) does not reset it.
    #[test]
    fn a_new_zstd_level_keeps_the_progress_count() {
        let _dog = watchdog("a_new_zstd_level_keeps_the_progress_count", Duration::from_secs(60));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let cs = ChunkStore::new(mem_store(&m, dir.path()), Options::default()).unwrap();
        cs.put(&xorshift(8 * KIB, 0x51a1_0001)).unwrap();
        cs.sync().unwrap();
        let c = cs.progress();
        assert!(c >= 1, "the sync ended an upload: {c}");
        let level = Options::default().zstd_level + 1;
        cs.set_zstd_level(level);
        assert_eq!(cs.level.load(Ordering::SeqCst), level, "the writer was replaced");
        assert_eq!(cs.progress(), c, "the new writer did not reset the count");
        cs.put(&xorshift(8 * KIB, 0x51a1_0002)).unwrap();
        cs.sync().unwrap();
        assert_eq!(cs.progress(), c + 1);
    }
}
