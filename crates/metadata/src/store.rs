//! `DictMetadataStore` — MetadataStore whose nodes are in the chunk store.
//!
//! The five metadata maps (`inode_data`, `dir_data`, `manifest_data`,
//! `xattr_data`, `refcounts`) are prolly trees (`pmap`): a read goes to the
//! pending edits of the map's overlay, then to the tree through the node
//! cache; no map is held whole in RAM. `commit()` applies the pending edits
//! to each tree, stores the root record with the five new tree roots, syncs
//! the chunk store, then writes a `RootUpdate` to the WAL for crash-safe
//! ordering.
//!
//! Locking order (always acquire in this order to prevent deadlocks):
//!   `inode_alloc`, then one `inodes` overlay shard, then the `inodes`
//!   tree root lock. The other maps are taken alone.
//!   No hot-path call holds the `io` lock; a commit takes it briefly.
//!   The `prolly::NodeCache` lock (`Rank::Store`) is a leaf: no other lock, read,
//!   decode or callback runs under it, so it may be taken under any lock above.
//!   Map trees (`pmap`): `commit_lock`, then `apply_lock`, then one overlay
//!   shard, then a tree root lock. `begin_commit` holds `apply_lock` only
//!   briefly: never across the write-log cut or a return to the file system.
//!   A flush is never called with a shard lock held; it holds `apply_lock`
//!   (`try_lock`) across its node reads and puts. `apply_lock` has `Rank::Apply`,
//!   below `Rank::Store`, so the engine front (`assert_none_at_least(Rank::Store)`)
//!   can run under it; no front call runs under a `Rank::Store` lock.
//!   A refcount change (read-modify-write) holds one `refcounts` overlay
//!   shard only for its check and edit (`MapTree::modify`); its tree read
//!   runs with no lock held.
//!   An inode change (`modify_inode`, `delete_inode`) is a
//!   read-modify-write of the `inodes` tree: one overlay shard only for its
//!   check and edit, the tree read with no lock held. `create_inode_at`
//!   probes the tree with no lock held, then takes `inode_alloc` and one
//!   overlay shard (the check and the edit).
//!   An xattr call holds one `xattrs` overlay shard (the shard of its
//!   inode) only to read or write one edit, or to copy the pending keys of
//!   the inode for a scan (`MapTree::scan_keys`); the tree reads, the spill
//!   of a large value and its ranged reads run with no lock held.
//!   A directory call holds one `dirs` overlay shard (the shard of the
//!   directory; timed as `Site::DirLive`, the root lock as `Site::DirData`)
//!   only for one check and edit (`MapTree::modify`) or to copy the pending
//!   keys of the directory for a scan; the tree reads and the reads of the
//!   scanned entries run with no lock held.
//!   The test flush hook and the unit-test read hook of a tree (`pmap`,
//!   `Rank::Store`) and the ref verify hook (`ref_verify_hook`) are leaves:
//!   each is cloned or taken out and called with no tree lock held (the
//!   verify hook, with no store lock at all).
//!   The commit stats lock (`last_stats`, `Rank::Store`, untimed) is a leaf: it
//!   is set once at the end of a successful commit and cloned by
//!   `last_commit_stats`; no other store-rank lock and no I/O runs under it.

use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}};

use chunk_store::lock_stats::{self, Site};
use chunk_store::sync::{self, Rank};
use slicefs_traits::key::{ObjectKey, KEY_BYTES};
use crate::store_io::{NodeRead, NodeReader, NodeWrite, NodeWriter};
use chunk_store::ChunkStore;
use slicefs_traits::metadata::{DirEntry, InodeId, InodeMeta, MetaError, MetadataStore};

use crate::commit::{Commit, MAX_MESSAGE, read_commit, write_commit};
use crate::registry::{RefEntry, RefId, RefKind, Registry, CHECKPOINT_MARGIN, MAX_CHECKPOINT_BYTES, MAX_REFS};
use crate::head::HeadRecord;
use crate::store_io::StoreIo;
use crate::pmap::{MapTree, Taken, TreeIo};
use crate::wal::{Lsn, WalCut, WalEntry, WalError, WalStrategy};

use crate::inode_alloc::InodeAlloc;
use crate::dirent::{dir_range, entry_key, kind_of, DirKey, DirValue, KIND_DIR};
use crate::manifest::{intern_manifest, load_manifest};
use crate::xattr::{fits_inline, xattr_range, XattrKey, XattrValue};

// S_IFDIR bit mask (POSIX directory type)
const S_IFMT: u32 = 0o0_170_000;

/// Byte layout of the root record that `commit` writes: fixed-width fields,
/// little-endian. Each `*_DATA` field (and `REFCOUNTS`) is the root of the
/// prolly tree of a map.
pub(crate) mod root_rec {
    use super::KEY_BYTES as D;
    pub const ROOT_DIR_INO: usize = 0;
    pub const NEXT_INO: usize = ROOT_DIR_INO + 8;
    pub const INODE_DATA: usize = NEXT_INO + 8;
    pub const DIR_DATA: usize = INODE_DATA + D;
    pub const MANIFEST_DATA: usize = DIR_DATA + D;
    pub const XATTR_DATA: usize = MANIFEST_DATA + D;
    pub const REFCOUNTS: usize = XATTR_DATA + D;
    pub const LOGICAL_BYTES: usize = REFCOUNTS + D;
    pub const INODE_COUNT: usize = LOGICAL_BYTES + 8;
    /// Total size in bytes (197 with 33-byte keys).
    pub const SIZE: usize = INODE_COUNT + 8;
}

/// Longest directory entry name in bytes (statfs reports namelen 255).
const NAME_MAX: usize = 255;

/// A map tree is flushed (its overlay applied to the working root) once
/// this many of its entries are dirty.
#[cfg(not(test))]
const TREE_FLUSH: usize = 16_384;
#[cfg(test)]
const TREE_FLUSH: usize = 8;

/// Points in `finish_commit` for `DictMetadataStore::test_fail_next_commit_at`.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CommitFault {
    /// The nodes are written, nothing is synced. The root record is put; the
    /// trees have no new roots yet (the commit fails, its edits are requeued).
    BeforeSync = 1,
    /// The nodes and the content are synced, the root is not logged.
    BeforeRoot = 2,
    /// Every tree has applied its edits (nodes written), the root record is
    /// not put. The trees have no new roots yet.
    AfterApply = 3,
    /// The trees have their new roots and the overlays are settled; the chunk
    /// store is not synced. The edits are in the working roots: a failure here
    /// loses nothing, and the next commit syncs and logs them.
    AfterInstall = 4,
    /// The chunk store is synced, the file content (pre-root sync) is not.
    BeforePreRootSync = 5,
    /// The commit object is written and its node write ended; the trees have
    /// no new roots and nothing is synced. A crash here leaves the previous
    /// head and the whole registry, and a commit object that nothing names.
    AfterCommitObject = 6,
}

/// A map tree, for the test hooks `test_fail_next_flush_of` and
/// `test_set_flush_hook_of`.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestTree {
    Inode,
    Dir,
    Manifest,
    Xattr,
    Refcount,
}

/// The work one commit did on one map tree (see [`CommitStats`]).
#[derive(Clone, Debug, Default)]
pub struct TreeStats {
    /// The map name (`manifest_data`, ...).
    pub name: &'static str,
    /// Levels of the tree after the commit (1 for a leaf root).
    pub height: u8,
    /// Entries of the tree after the commit.
    pub entries: u64,
    /// Counts of the apply of the commit's edits (all zero if there were none).
    pub apply: prolly::ApplyStats,
}

/// The work of the last successful commit (`DictMetadataStore::last_commit_stats`).
/// It counts the commit's own tree applies and the root record. Edits that a
/// flush wrote to a tree before the commit are not in it.
#[derive(Clone, Debug, Default)]
pub struct CommitStats {
    /// Tree nodes loaded by the commit's applies (cache hits included).
    pub nodes_read: u64,
    /// Nodes written: the tree applies plus the root record.
    pub nodes_written: u64,
    /// Bytes written: the tree applies plus the 197-byte root record.
    pub bytes_written: u64,
    /// Of `nodes_read`, the nodes the cache gave.
    pub cache_hits: u64,
    /// Wall time of `begin_commit` plus the time of `finish_commit` up to the
    /// chunk store sync, in milliseconds (the time between the two calls is
    /// not in it).
    pub presync_ms: f64,
    /// One entry per map tree.
    pub trees: Vec<TreeStats>,
}

/// What a commit took at its cut (`DictMetadataStore::begin_commit`): the
/// whole state that its root record holds. `finish_commit` writes it with the
/// gate released and reads no live map, so the root never has half of an
/// operation that came after the cut (#108).
pub struct PreparedCommit<'a> {
    /// One commit at a time, from the cut to the root: roots stay in order.
    _serial: sync::MutexGuard<'a, ()>,
    store: &'a DictMetadataStore,
    /// The root is logged. Else (an error, or dropped unfinished) the
    /// edits it took are dirty again (if the trees are not installed).
    done: bool,
    /// The map trees have their new roots (`finish_inner`). Else (an error
    /// before that, or dropped) their overlays are requeued and the
    /// prepared state ends.
    installed: bool,
    changes: u64,
    /// `wal_fail_seq` at the cut: failures up to it end with this root.
    fail_seq: u64,
    next_ino: u64,
    /// The manifest tree at the cut and the edits taken from its overlay.
    manifest_root: chunk_store::ObjectId,
    manifest: Taken<u64, ObjectKey>,
    /// The refcount tree at the cut and the edits taken from its overlay.
    refcount_root: chunk_store::ObjectId,
    refcounts: Taken<ObjectKey, u64>,
    /// The xattr tree at the cut and the edits taken from its overlay.
    xattr_root: chunk_store::ObjectId,
    xattrs: Taken<XattrKey, XattrValue>,
    /// The inode tree at the cut and the edits taken from its overlay.
    inode_root: chunk_store::ObjectId,
    inodes: Taken<u64, InodeMeta>,
    /// The directory tree at the cut and the edits taken from its overlay.
    dir_root: chunk_store::ObjectId,
    dirs: Taken<DirKey, DirValue>,
    logical_bytes: u64,
    inode_count: u64,
    wal: Option<Arc<dyn WalStrategy>>,
    cut: Option<WalCut>,
    /// Wall time of `begin_commit`, in milliseconds (for `CommitStats::presync_ms`).
    begin_ms: f64,
    /// The message of the commit object (`begin_commit_with`); not empty.
    message: Option<String>,
}

/// What one commit did (`finish_commit_outcome`). The caller gets its own
/// commit key here: a read of the head after the call can see the commit of
/// another caller (the commit timer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitOutcome {
    /// The root record that the commit installed.
    pub root: ObjectKey,
    /// The head commit after this commit.
    pub commit: ObjectKey,
    /// True when this commit wrote a commit object. False when the tree
    /// equals the tree of the head commit: the head commit is returned, and
    /// the message is dropped.
    pub new: bool,
    /// The first parent of the commit object that this commit wrote (the
    /// head commit before it). `None` when it wrote no commit object, or
    /// when the store had no head commit (a first commit).
    pub parent: Option<ObjectKey>,
}

impl Drop for PreparedCommit<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.store.requeue_all(self.installed);
        }
    }
}

/// The name of a new entry: not empty, at most `NAME_MAX` bytes (so its key
/// is at most 263 bytes, below `prolly::MAX_KEY`).
fn check_name(name: &str) -> Result<(), MetaError> {
    if name.is_empty() {
        return Err(MetaError::InvalidName("empty name".into()));
    }
    if name.len() > NAME_MAX {
        return Err(MetaError::NameTooLong(name.len()));
    }
    Ok(())
}
const S_IFDIR: u32 = 0o0_040_000;

/// Concrete `MetadataStore`; its nodes are in the chunk store (`StoreIo`).
///
/// All operations are lock-safe and `Send + Sync`.
///
/// Locking order: see the module comment.
/// A lock of the store internals (rank 6, see `chunk_store::sync`).
fn lk<T>(v: T) -> sync::Mutex<T> {
    sync::Mutex::new(Rank::Store, v)
}

/// A sync run before a root is logged (see `DictMetadataStore::set_pre_root_sync`).
pub type PreRootSync = Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>;

pub struct DictMetadataStore {
    /// Node store — used for all put_node/get_node calls.
    io: Arc<Mutex<StoreIo>>,
    /// The chunk store of `io`: hot-path node reads and writes use it with
    /// no lock held (`NodeReader`, a `NodeWriter` per call).
    cs: Arc<ChunkStore>,
    /// Hot-path node puts since the last commit sync, and the first put
    /// error since then: the next commit syncs them, or fails with the error
    /// (the `StoreIo` lock is not on the hot path).
    unsynced_puts: AtomicU64,
    /// Dirty entries of a map tree at which the hot path flushes it
    /// (`TREE_FLUSH`; tests lower it with `test_set_tree_flush`).
    tree_flush: AtomicUsize,
    put_error: sync::Mutex<Option<std::io::Error>>,
    /// The first refcount change that a tree read error dropped (never
    /// cleared): every later commit of this store fails before its install,
    /// so no root holds the wrong count. A reload replays the write log on
    /// the last good root, which applies the change again.
    refcount_error: sync::Mutex<Option<String>>,
    /// Inode-number allocator.
    inode_alloc: sync::Mutex<InodeAlloc>,
    /// The inodes: a prolly tree (key: the ino, 8 bytes big endian; value:
    /// the inline record of `inode::serialize_inode`, 56 or 72 bytes, no
    /// tag) and an overlay of the changes not in the tree yet (see `pmap`).
    /// Clean inodes are read through the node cache. The overlay shards are
    /// timed as `Site::InodeLive`, the root lock as `Site::InodeData`.
    /// Lock order: `inode_alloc`, an overlay shard, the root lock.
    inodes: MapTree<u64, InodeMeta>,
    /// The directory entries, one per name: a prolly tree (key: the
    /// directory ino, 8 bytes big endian, then the name bytes; value: the
    /// child ino, 8 bytes little endian, and its type byte, see `dirent`)
    /// and an overlay sharded by the directory ino. Every directory has `.`
    /// and `..`. The overlay shards are timed as `Site::DirLive`, the root
    /// lock as `Site::DirData`.
    dirs: MapTree<DirKey, DirValue>,
    /// Count of mutations so far, and its value at the last commit: the
    /// commit timer commits only when they differ.
    changes: AtomicU64,
    committed_changes: AtomicU64,
    /// Maps file inode number → current manifest `ObjectKey`: a prolly tree
    /// (key: the ino, 8 bytes big endian; value: the 33-byte key) and an
    /// overlay of the changes not in the tree yet (see `pmap`). Its locks
    /// are timed as `Site::ManifestData`.
    manifest: MapTree<u64, ObjectKey>,
    /// The chunk store, node cache and config of the map trees.
    trees: TreeIo,
    /// One tree apply at a time: a hot-path flush holds it (`try_lock`)
    /// across its node reads and puts; `begin_commit` takes it briefly to
    /// wait out a flush and set `prepared`; `finish_commit` takes it to
    /// install the new roots. `Rank::Apply`, below `Rank::Store`: the engine
    /// front runs under it (INT-06). Untimed.
    apply_lock: sync::Mutex<()>,
    /// A commit is between its cut and the install of its roots: flushes
    /// skip, so no edit after the cut reaches the committed roots. Read and
    /// written under `apply_lock`.
    prepared: AtomicBool,
    /// The xattrs, one entry per name: a prolly tree (key: the ino, 8 bytes
    /// big endian, then the name bytes; value: a tag, then the value inline
    /// or the key of a spilled value, see `xattr`) and an overlay sharded by
    /// the ino. Its locks are timed as `Site::XattrData`.
    xattrs: MapTree<XattrKey, XattrValue>,
    /// Called in `commit()` after the metadata objects are synced and before
    /// the root is logged: makes the file content (chunk store) durable.
    pre_root_sync: sync::Mutex<Option<PreRootSync>>,
    /// Reference counts for content `ObjectKey`s: a prolly tree (key: the
    /// 33-byte content key; value: the count, 8 bytes little endian) and an
    /// overlay (see `pmap`). Incremented when a manifest references a block;
    /// decremented on manifest replacement or inode deletion. Its locks are
    /// timed as `Site::Refcounts`.
    refcounts: MapTree<ObjectKey, u64>,
    /// Running total of logical bytes — sum of all inode `size` fields.
    ///
    /// Updated atomically in `create_inode` (+size), `update_inode` (delta),
    /// and `delete_inode` (-size).  Never goes below 0.
    logical_bytes: AtomicU64,
    /// Running count of all inodes (including the root directory).
    ///
    /// Incremented in `create_inode` and `create_directory`, decremented in
    /// `delete_inode`.  Initialized to `1` (root inode) on `new()`, read from
    /// the root record on `load_from_root()`.
    inode_count: AtomicU64,
    /// Optional WAL strategy — routes all Dictionary mutations to durable storage.
    ///
    /// Set via `set_wal()` after construction. When None, mutations are not logged.
    wal: sync::Mutex<Option<Arc<dyn WalStrategy>>>,
    /// Count of failed appends to the write log, and the count that the last
    /// root covers. While they differ, the log may have a torn record, and
    /// records after it cannot be read. Until the next commit (which starts
    /// a new segment from the root), every `flush_wal` fails, so an fsync
    /// never reports durable what is not. A commit clears only the failures
    /// before its cut (#108).
    wal_fail_seq: AtomicU64,
    wal_fail_cleared: AtomicU64,
    /// One commit at a time (see `PreparedCommit`). Lock order: the commit
    /// gate of the file system, then this. The cut runs with this lock held
    /// and takes the file system's own locks (cells, short maps), so it has
    /// `Rank::Rename` (rank 2: below them, above the gate), not the store rank.
    commit_lock: sync::Mutex<()>,
    /// Test fault: the next `finish_commit` stops with an error at this
    /// point (see `test_fail_next_commit_at`); 0: none.
    commit_fault: std::sync::atomic::AtomicU8,
    /// Last committed root digest — updated by `commit()`; the online-GC skip reads it (`current_root`).
    last_root: sync::Mutex<Option<ObjectKey>>,
    /// The work of the last successful commit. A leaf lock (see the lock-order comment).
    last_stats: sync::Mutex<CommitStats>,
    /// The ref that owns this store, the node id and the head commit (see
    /// `RefState`). A leaf lock: no I/O runs under it.
    refs: sync::Mutex<RefState>,
    /// Test clock for the commit time, in Unix seconds (0: system time).
    clock_override: AtomicU64,
    /// Test hook of a raw-hash `put_ref` (between the closure verify and the
    /// publish) and of `put_ref_fresh` (before the publish)
    /// (`test_set_ref_verify_hook`). A leaf lock: the hook is cloned
    /// out and called with no lock held.
    ref_verify_hook: sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

/// A copy of the registry, the head and the registry epoch, taken under one
/// `refs` lock hold (see [`DictMetadataStore::gc_capture`]).
pub struct GcCapture {
    pub registry: Registry,
    pub head: Option<(ObjectKey, ObjectKey)>,
    pub epoch: u64,
}

/// What a commit needs to name itself: the owner ref, the node id and the
/// head (commit key, tree key). A store made by `new` or `load_from_root`
/// is detached (owner NIL, node zero, no head) until `attach_refs`.
struct RefState {
    owner: RefId,
    node_id: [u8; 16],
    head: Option<(ObjectKey, ObjectKey)>,
    /// The refs of the store; every `RootUpdate` carries a checkpoint of it.
    /// Empty when detached.
    registry: Registry,
    /// Grows by 1 on every `put_ref` and `del_ref` (a GC skip reads it).
    epoch: u64,
    /// Loaded by `load_from_root` and not attached yet: the store on disk
    /// may have refs that this empty registry does not hold, so a commit
    /// (its checkpoint would drop them) and a ref change are refused.
    needs_attach: bool,
}

impl RefState {
    fn detached() -> Self {
        RefState { owner: RefId::NIL, node_id: [0; 16], head: None, registry: Registry::new(), epoch: 0, needs_attach: false }
    }
}

/// What `DictMetadataStore::attach_refs` sets: the ref that owns the store,
/// the node ID of the store (every commit object carries it) and its head,
/// as `(commit key, tree key)`, and the registry that the last `RootUpdate`
/// held.
pub struct RefsInit {
    pub owner: RefId,
    pub node_id: [u8; 16],
    pub head: Option<(ObjectKey, ObjectKey)>,
    pub registry: Registry,
}

/// Why `put_ref` or `del_ref` refused a change. The memory registry does not
/// change. Every variant but `Store` writes no record; a `Store` error of a
/// failed write-log sync may leave the record on disk, so the change may or
/// may not survive a crash before the next commit (whose checkpoint settles it).
#[derive(Debug, thiserror::Error)]
pub enum RefChangeError {
    /// The owner ref follows the head commit: only a commit moves it, and
    /// it is never deleted (a store whose owner ref is gone or names another
    /// commit does not mount).
    #[error("registry change refused: ref {0} is the owner ref of this store; only a commit moves it")]
    OwnerRef(RefId),
    /// The default ref is not deleted.
    #[error("registry change refused: ref {0} is the default ref")]
    DefaultRef(RefId),
    /// A ref target must be a commit object that the store holds (D3).
    #[error(
        "registry change refused: ref {id}{name}: target {target} is not a commit: {reason}",
        name = name_suffix(name),
        target = target.to_hex()
    )]
    NotACommit { id: RefId, name: Option<String>, target: ObjectKey, reason: String },
    /// The commit of a raw-hash target is not whole: an object of its state
    /// (a tree node, a manifest, a content object or a chunk) is missing or
    /// damaged. A ref to it would point at lost data. Nothing changes
    /// (protocol C step 3, phase 32). A read I/O error, a store wait
    /// timeout or an index read error of a chunk check during the verify is
    /// `Store` instead (review IN-06).
    #[error(
        "registry change refused: ref {id}{name}: target {target} is not whole in the store: {reason}",
        name = name_suffix(name),
        target = target.to_hex()
    )]
    TargetUnresolved { id: RefId, name: Option<String>, target: ObjectKey, reason: String },
    /// A GC runs, and the target is neither the head commit nor the target
    /// of a ref: the GC took its roots before this ref, so it may sweep
    /// objects of the target. Nothing changes; retry after the GC (protocol
    /// C, phase 32 research A2). `put_ref` gives it for a raw-hash target;
    /// `put_ref_fresh` gives it when a GC began after `s0` and still runs at
    /// the publish.
    #[error(
        "registry change refused: ref {id}{name}: a GC is running and target {target} is not the head and no ref names it; retry after the GC",
        name = name_suffix(name),
        target = target.to_hex()
    )]
    GcRunning { id: RefId, name: Option<String>, target: ObjectKey },
    /// The GC state changed before the write of the ref, and no GC runs now
    /// (else the error is `GcRunning`). `put_ref`: a GC began (and maybe
    /// ended) during each of the verifies of a raw-hash target, so it gave
    /// up at its retry limit (review WR-03, phase 32). `put_ref_fresh`: a GC
    /// began after `s0` and ended before the publish. Nothing changes; retry
    /// later.
    #[error(
        "registry change refused: ref {id}{name}: the GC state changed before the write of the ref to target {target} (a GC began or ran); retry later",
        name = name_suffix(name),
        target = target.to_hex()
    )]
    GcChangedDuringVerify { id: RefId, name: Option<String>, target: ObjectKey },
    /// The store has no write log: the change would live in memory only.
    #[error("registry change refused: this store has no write log")]
    NoWriteLog,
    /// The store was loaded with `load_from_root` and has no registry
    /// attached (`attach_refs`).
    #[error("registry change refused: this store has no registry attached")]
    NotAttached,
    /// The registry holds `MAX_REFS` refs already.
    #[error("registry change refused: the registry holds {max} refs, the most it can hold")]
    TooManyRefs { max: usize },
    /// The checkpoint would be over `MAX_CHECKPOINT_BYTES`.
    #[error("registry change refused: the registry checkpoint would be {len} bytes, over {max}")]
    CheckpointTooLarge { len: usize, max: usize },
    /// `update_ref` found no ref with this ID.
    #[error("registry change refused: no ref {0}")]
    NoRef(RefId),
    /// The change function of `update_ref` refused the change; the text is
    /// its own.
    #[error("{0}")]
    Refused(String),
    /// An entry over the limits, or a write-log error.
    #[error(transparent)]
    Store(#[from] MetaError),
}

/// ` (name)` for the text of an error about a ref with a `name`, else empty.
fn name_suffix(name: &Option<String>) -> String {
    name.as_ref().map_or_else(String::new, |n| format!(" ({n})"))
}

impl DictMetadataStore {
    /// Create a new store with a root directory at inode 1.
    pub fn new(io: Arc<Mutex<StoreIo>>) -> Self {
        // Build root inode + dir entries via put_node, then flush
        let (cs, trees) = {
            let g = lock_stats::lock(&io, Site::Io);
            (Arc::clone(g.store()), TreeIo::new(Arc::clone(g.store()), g.node_cache(), g.tree_config()))
        };
        // The empty manifest tree; a put error fails the next commit (as a
        // hot-path put error does).
        let (empty, put_error) = match prolly::empty_root(&cs) {
            Ok(r) => (r, None),
            Err(e) => (chunk_store::ObjectId(ObjectKey::ZERO.0), Some(std::io::Error::other(e))),
        };
        // Use current process uid/gid so the mounting user can write to root.
        // On non-unix, falls back to 0/0 (callers like `seed` update root inode
        // from the source directory metadata afterwards).
        #[cfg(unix)]
        let (uid, gid) = (unsafe { libc::getuid() }, unsafe { libc::getgid() });
        #[cfg(not(unix))]
        let (uid, gid) = (0u32, 0u32);
        let mut root_meta = InodeMeta::new_directory(1, uid, gid, S_IFDIR | 0o755);
        // A new file system starts now, not at the epoch (shown as 1969).
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        root_meta.mtime_sec = now.as_secs() as _;
        root_meta.mtime_nsec = now.subsec_nanos() as _;
        root_meta.ctime_sec = root_meta.mtime_sec;
        root_meta.ctime_nsec = root_meta.mtime_nsec;
        // The root inode and the `.` and `..` of the root directory go into
        // the empty trees through the overlays; the first commit writes them.
        let inodes = MapTree::with_sites("inode_data", Site::InodeLive, Site::InodeData, empty);
        inodes.write(1, Some(root_meta));
        let dirs = MapTree::with_sites("dir_data", Site::DirLive, Site::DirData, empty);
        for name in [".", ".."] {
            dirs.write(entry_key(1, name), Some(DirValue { ino: 1, kind: KIND_DIR }));
        }

        DictMetadataStore {
            io,
            cs,
            unsynced_puts: AtomicU64::new(0),
            tree_flush: AtomicUsize::new(TREE_FLUSH),
            put_error: lk(put_error),
            refcount_error: lk(None),
            inode_alloc: lk(InodeAlloc::new()).timed(Site::InodeAlloc),
            inodes,
            dirs,
            changes: AtomicU64::new(0),
            committed_changes: AtomicU64::new(0),
            manifest: MapTree::new("manifest_data", Site::ManifestData, empty),
            trees,
            apply_lock: sync::Mutex::new(Rank::Apply, ()),
            prepared: AtomicBool::new(false),
            xattrs: MapTree::new("xattr_data", Site::XattrData, empty),
            pre_root_sync: lk(None),
            refcounts: MapTree::new("refcounts", Site::Refcounts, empty),
            logical_bytes: AtomicU64::new(0),
            inode_count: AtomicU64::new(1),
            wal: lk(None).timed(Site::Wal),
            wal_fail_seq: AtomicU64::new(0),
            wal_fail_cleared: AtomicU64::new(0),
            commit_lock: sync::Mutex::new(Rank::Rename, ()),
            commit_fault: std::sync::atomic::AtomicU8::new(0),
            last_root: lk(None),
            last_stats: lk(CommitStats::default()),
            refs: lk(RefState::detached()),
            clock_override: AtomicU64::new(0),
            ref_verify_hook: lk(None),
        }
    }
}

// Note: Default is no longer impl'd — DictMetadataStore::new() requires an io: Arc<Mutex<StoreIo>>

impl DictMetadataStore {
    /// Access the node store (for content operations like `put_node`
    /// via `&mut *io_guard`).
    ///
    /// # Warning
    /// Do NOT hold this lock while calling any other `DictMetadataStore` method.
    /// Those methods acquire the same lock internally; double-locking will deadlock.
    pub fn io(&self) -> &Arc<Mutex<StoreIo>> {
        &self.io
    }

    /// Increment the reference count for `digest` by 1.
    ///
    /// Creates the entry (starting at 1) if it does not yet exist.
    ///
    /// Saturates at `u64::MAX` — blocks at `u64::MAX` are *immortal* and will
    /// never be garbage-collected.  A tracing warning is emitted the first time
    /// a block reaches saturation.
    pub fn increment_refcount(&self, digest: &ObjectKey) {
        self.changes.fetch_add(1, Ordering::Relaxed);
        // A saturated count does not change.
        if self.change_refcount(digest, |c| (c != u64::MAX).then(|| c + 1)) == Some(u64::MAX) {
            tracing::warn!(
                "refcount saturated for block — block is now immortal and will not be GC'd"
            );
        }
    }

    /// Decrement the reference count for `digest` by 1.
    ///
    /// Removes the entry entirely when the count reaches 0.
    /// Does nothing if `digest` is not tracked (no edit is written).
    ///
    /// If the current count is `u64::MAX` (saturated / immortal), this is a
    /// no-op — immortal blocks are never freed.
    pub fn decrement_refcount(&self, digest: &ObjectKey) {
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.change_refcount(digest, |c| (c != u64::MAX && c != 0).then(|| c - 1));
    }

    /// The read-modify-write of a count (the `pmap` protocol): `step` gets
    /// the count of `digest` (0: no entry) and gives the new count, or
    /// `None` to change nothing. A count of 0 is deleted. Gives the new
    /// count if it changed. A tree read error is logged and the count does
    /// not change; the error is kept in `refcount_error`, so no later
    /// commit of this store succeeds.
    fn change_refcount(&self, digest: &ObjectKey, step: impl Fn(u64) -> Option<u64>) -> Option<u64> {
        let mut tree = None;
        loop {
            let done = self.refcounts.modify(*digest, tree.take(), |cur| match step(cur.unwrap_or(0)) {
                Some(0) => (Some(None), Some(0)),
                Some(n) => (Some(Some(n)), Some(n)),
                None => (None, None),
            });
            if let Some(changed) = done {
                if changed.is_some() {
                    self.flush_trees();
                }
                return changed;
            }
            // Not in the overlay: read the tree with no lock held, then
            // check again (a flush or commit between them retries).
            match self.refcounts.read_with_generation(&self.trees, digest) {
                Ok(t) => tree = Some(t),
                Err(e) => {
                    tracing::warn!("refcount of {digest:?}: {e}");
                    let mut k = self.refcount_error.lock();
                    if k.is_none() {
                        *k = Some(format!("refcount of {digest:?}: {e}"));
                    }
                    return None;
                }
            }
        }
    }

    /// Return the current reference count for `digest`, or `0` if not
    /// tracked (or if the tree read fails: the error is logged).
    pub fn get_refcount(&self, digest: &ObjectKey) -> u64 {
        match self.refcounts.read(&self.trees, digest) {
            Ok(c) => c.unwrap_or(0),
            Err(e) => {
                tracing::warn!("refcount of {digest:?}: {e}");
                0
            }
        }
    }

    /// Return the number of blocks whose reference count has saturated at `u64::MAX`.
    ///
    /// Saturated blocks are *immortal* — they will never be garbage-collected.
    /// A non-zero count here indicates the GC dead-letter queue has accumulated
    /// blocks; this is surfaced as a warning in `slicefs scrub`.
    ///
    /// A scrub-time scan: one cursor over the whole refcount tree plus the
    /// pending edits (`MapTree::for_each_value`), O(map) time and bounded
    /// memory. Exact when no refcount changes meanwhile (a flush or a
    /// commit during the scan does not change the result).
    pub fn saturated_refcount_count(&self) -> Result<usize, MetaError> {
        let mut n = 0;
        self.refcounts.for_each_value(&self.trees, |c| n += usize::from(c == u64::MAX))?;
        Ok(n)
    }

    /// Return the current logical byte total — the sum of all inode `size` fields.
    ///
    /// This is the "logical" space consumed by the filesystem, before deduplication.
    /// Dividing logical_bytes by (dict.len() * 92) gives the dedup ratio.
    pub fn logical_bytes(&self) -> u64 {
        self.logical_bytes.load(Ordering::Relaxed)
    }

    /// Return the current inode count (total number of live inodes including root).
    ///
    /// Updated atomically in `create_inode`/`create_directory` (+1) and
    /// `delete_inode` (-1, saturating).  Read from the root record by
    /// `load_from_root()` (no walk).
    pub fn inode_count(&self) -> u64 {
        self.inode_count.load(Ordering::Relaxed)
    }

    /// Set the WAL strategy. Must be called before any mutations if durability is desired.
    ///
    /// Replaces any previously set WAL (the old one is dropped; not flushed).
    pub fn set_wal(&mut self, wal: Box<dyn WalStrategy>) {
        *self.wal.lock() = Some(Arc::from(wal));
    }

    /// Set the sync that `commit()` runs before it logs a root (see
    /// `pre_root_sync`).
    pub fn set_pre_root_sync(&self, f: PreRootSync) {
        *self.pre_root_sync.lock() = Some(f);
    }

    /// Flush all buffered WAL mutations to disk and call sync_all.
    ///
    /// This is called by the fsync FUSE callback to ensure durability.
    /// Returns Ok(()) when no WAL is configured.
    pub fn flush_wal(&self) -> Result<(), WalError> {
        if self.wal_fail_seq.load(Ordering::SeqCst) != self.wal_fail_cleared.load(Ordering::SeqCst) {
            return Err(WalError::Io(std::io::Error::other(
                "an earlier write-log append failed; nothing is durable until the next commit",
            )));
        }
        if let Some(w) = self.wal_handle() {
            w.flush_and_sync()?;
        }
        Ok(())
    }

    /// Flush remaining mutations and shut down the WAL cleanly.
    ///
    /// Should be called before dropping the store (e.g., in `destroy()`).
    pub fn shutdown_wal(&self) -> Result<(), WalError> {
        if let Some(w) = self.wal_handle() {
            w.shutdown()?;
        }
        Ok(())
    }

    /// Take the next new inode number and insert nothing, so a caller can
    /// lock the number's stripe before the inode is linked (mkdir, D-08),
    /// then create it with `create_directory_at`. A number reserved and not
    /// used is skipped, as a failed create skips one; replay never sees it.
    pub fn reserve_ino(&self) -> InodeId {
        self.inode_alloc.lock().allocate_ino()
    }

    /// Make the next new inode number at least `ino` (never lower). Replay
    /// of the write log calls this before each create: a request that failed
    /// after it took an inode number (for example EEXIST) logged nothing, so
    /// replay skips that number the same way the live mount did.
    pub fn advance_next_ino(&self, ino: InodeId) {
        let mut m = self.inode_alloc.lock();
        if m.next_ino() < ino {
            m.set_next_ino(ino);
        }
    }

    /// Says that every record of the write log up to `upto` was applied by the
    /// caller (see `WalStrategy::replayed`): the next commit covers them. The
    /// mount calls it after it applied the ref records and the requests of
    /// the journal. `None` or no write log: nothing.
    pub fn note_replayed(&self, upto: Option<crate::wal::JournalLsn>) {
        if let (Some(upto), Some(w)) = (upto, self.wal_handle()) {
            w.replayed(upto);
        }
    }

    /// The journal of the branch of the write log, for a replay.
    pub fn branch_log(&self) -> Option<Arc<storage_engine::BranchLog>> {
        self.wal_handle().and_then(|w| w.branch_log().cloned())
    }

    /// Append a file system request to the write log (#20). Durable after the
    /// next `flush_wal` (fsync) or commit; a commit makes it part of a root.
    pub fn log_op(&self, bytes: Vec<u8>) {
        let lsn = self.log_append(bytes);
        self.log_write_out(lsn);
    }

    /// First half of `log_op` (LOCK-04): put the record in the write log's
    /// memory queue and return its LSN. Memory only (a copy and a short
    /// queue lock), so a request calls it under the locks of its apply.
    /// `None`: no write log, or the append failed (then fsync fails until
    /// the next commit).
    pub fn log_append(&self, bytes: Vec<u8>) -> Option<Lsn> {
        let w = self.wal_handle()?;
        match w.append(&WalEntry::Op { bytes }) {
            Ok(lsn) => Some(lsn),
            Err(e) => {
                self.note_wal_failure(&e);
                None
            }
        }
    }

    /// Second half of `log_op`: write the records up to `lsn` out (PerOp:
    /// into the segment file and the kernel). A request calls it after it
    /// released its apply locks and before it replies. Does nothing for
    /// `None`.
    pub fn log_write_out(&self, lsn: Option<Lsn>) {
        let (Some(lsn), Some(w)) = (lsn, self.wal_handle()) else { return };
        if let Err(e) = w.write_out(lsn) {
            // A wait for another thread's record write that reached its
            // limit lost nothing (issue #170): the record stays queued, and
            // the next write-out, fsync or commit writes it. Only a real
            // failure makes every later fsync fail.
            if crate::wal::is_write_wait(&e) {
                eprintln!("write log: {e}; the record stays queued (the next write-out, fsync or commit writes it)");
                return;
            }
            self.note_wal_failure(&e);
        }
    }

    /// The in-memory state is already correct. A failed append or write-out
    /// is reported by every later flush_wal (fsync) until the next commit
    /// starts a new segment (#20).
    fn note_wal_failure(&self, e: &WalError) {
        eprintln!("write log append failed (fsync fails until the next commit): {e}");
        self.wal_fail_seq.fetch_add(1, Ordering::SeqCst);
    }

    /// Point directory `dir_ino`'s `..` entry at `parent_ino` (directory
    /// move): a read-modify-write of the `..` entry (`NotADirectory` if
    /// `dir_ino` has none).
    pub fn set_parent(&self, dir_ino: InodeId, parent_ino: InodeId) -> Result<(), MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.dirs.read_modify_write(&self.trees, &entry_key(dir_ino, ".."), |cur| match cur {
            None => (None, Err(MetaError::NotADirectory(dir_ino))),
            Some(_) => (Some(Some(DirValue { ino: parent_ino, kind: KIND_DIR })), Ok(())),
        })??;
        self.flush_trees();
        Ok(())
    }

    /// True if `ino` is a directory: it has a `.` entry (one read).
    fn is_dir(&self, ino: InodeId) -> Result<bool, MetaError> {
        Ok(self.dirs.read(&self.trees, &entry_key(ino, "."))?.is_some())
    }

    /// `Ok` if `ino` is a directory, else `NotADirectory`.
    fn check_dir(&self, ino: InodeId) -> Result<(), MetaError> {
        if self.is_dir(ino)? { Ok(()) } else { Err(MetaError::NotADirectory(ino)) }
    }

    /// The error of an entry `parent`/`name` that is absent: `NotADirectory`
    /// if `parent` is not a directory, else `NotFound(0)`.
    fn missing_entry(&self, parent: InodeId) -> MetaError {
        match self.check_dir(parent) {
            Ok(()) => MetaError::NotFound(0),
            Err(e) => e,
        }
    }

    /// Add the entry `name -> value` to directory `parent` if the name is
    /// free (a read-modify-write: `AlreadyExists(value.ino)` if the name is
    /// pending or in the tree). The caller checks the name and the parent.
    fn add_entry(&self, parent: InodeId, name: &str, value: DirValue) -> Result<(), MetaError> {
        self.dirs.read_modify_write(&self.trees, &entry_key(parent, name), |cur| match cur {
            Some(_) => (None, Err(MetaError::AlreadyExists(value.ino))),
            None => (Some(Some(value)), Ok(())),
        })??;
        self.flush_trees();
        Ok(())
    }

    /// Call `f` with the name, child ino and type byte of each entry of
    /// directory `ino` (`.` and `..` too) in name byte order, streamed from
    /// a range scan of `ino BE .. (ino + 1) BE` merged with the pending edits
    /// (`MapTree::scan_keys`); each entry is then read with no lock held (an
    /// entry removed meanwhile is skipped). `Break` stops it. Memory: the
    /// pending keys of the directory's shard in the range and one path of
    /// tree nodes, never a list of the entries. `NotADirectory` if `ino` has
    /// no `.` entry.
    pub fn for_each_dir_entry(
        &self,
        ino: InodeId,
        f: &mut dyn FnMut(&str, InodeId, u8) -> ControlFlow<()>,
    ) -> Result<(), MetaError> {
        self.for_each_dir_entry_after(ino, None, f)
    }

    /// `for_each_dir_entry` from the first name after `after` in name byte
    /// order (`None`: from the start). `after` need not be an entry any
    /// more: a resumed readdir goes on after the last name it gave.
    pub fn for_each_dir_entry_after(
        &self,
        ino: InodeId,
        after: Option<&str>,
        f: &mut dyn FnMut(&str, InodeId, u8) -> ControlFlow<()>,
    ) -> Result<(), MetaError> {
        self.check_dir(ino)?;
        let (mut start, end) = dir_range(ino);
        if let Some(name) = after {
            // The smallest key after the name (a name has no 0 byte).
            start = crate::pmap::TreeKey::encode(&entry_key(ino, name));
            start.push(0);
        }
        let mut bad = None;
        self.dirs.scan_keys(&self.trees, crate::pmap::shard_of(ino), &start, end.as_deref(), &mut |k| {
            let got = crate::dirent::name_of(k).and_then(|name| {
                Ok(self.dirs.read(&self.trees, &entry_key(ino, name))?.map(|v| (name, v)))
            });
            match got {
                Ok(Some((name, v))) => f(name, v.ino, v.kind),
                Ok(None) => ControlFlow::Continue(()),
                Err(e) => {
                    bad = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        bad.map_or(Ok(()), Err)
    }

    /// True if directory `ino` has no entry but `.` and `..`: the scan of
    /// `for_each_dir_entry` stops at the first other name (a few entries
    /// read, not a listing). `NotADirectory` if `ino` is not a directory.
    pub fn dir_is_empty(&self, ino: InodeId) -> Result<bool, MetaError> {
        let mut empty = true;
        self.for_each_dir_entry(ino, &mut |name, _, _| {
            if name == "." || name == ".." {
                ControlFlow::Continue(())
            } else {
                empty = false;
                ControlFlow::Break(())
            }
        })?;
        Ok(empty)
    }

    /// Delete every entry of directory `ino`, pending and in the tree: scans
    /// of at most `tree_flush` keys from a resume key, a delete for each, a
    /// flush between them; no lock is held across a scan.
    fn delete_dir_entries(&self, ino: InodeId) -> Result<(), MetaError> {
        let (mut from, end) = dir_range(ino);
        let batch = self.tree_flush.load(Ordering::Relaxed).max(1);
        loop {
            let mut keys: Vec<Vec<u8>> = Vec::new();
            self.dirs.scan_keys(&self.trees, crate::pmap::shard_of(ino), &from, end.as_deref(), &mut |k| {
                keys.push(k.to_vec());
                if keys.len() >= batch { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            })?;
            let Some(last) = keys.last() else { return Ok(()) };
            // The next scan starts just after the last key.
            from = last.clone();
            from.push(0);
            for k in &keys {
                self.dirs.write(DirKey::from_encoded(k)?, None);
            }
            self.flush_trees();
        }
    }

    /// Current metadata of `ino`: the overlay, else the inode tree.
    fn load_meta(&self, ino: InodeId) -> Result<InodeMeta, MetaError> {
        checked_inode(ino, self.inodes.read(&self.trees, &ino)?)?.ok_or(MetaError::NotFound(ino))
    }

    /// Change inode `ino` in one hold of its overlay shard lock (D-05): `f`
    /// gets the current metadata, and what it leaves is the new (dirty)
    /// state. A cold inode is read from the tree with no lock held, then
    /// checked again under the lock (`MapTree::read_modify_write`): two
    /// threads that change one inode never lose a change. `logical_bytes`
    /// follows the size change in the same hold. `f` must not call the store
    /// or take a lock. `NotFound` if there is no such inode.
    pub fn modify_inode<R>(&self, ino: InodeId, f: impl FnOnce(&mut InodeMeta) -> R) -> Result<R, MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        let r = self.inodes.read_modify_write(&self.trees, &ino, |cur| match checked_inode(ino, cur) {
            Err(e) => (None, Err(e)),
            Ok(None) => (None, Err(MetaError::NotFound(ino))),
            Ok(Some(mut m)) => {
                let old_size = m.size;
                let r = f(&mut m);
                debug_assert_eq!(m.ino, ino, "modify_inode must not change the inode number");
                self.add_size(old_size, m.size);
                (Some(Some(m)), Ok(r))
            }
        })??;
        self.flush_trees();
        Ok(r)
    }

    /// `logical_bytes` after an inode size went from `old` to `new`
    /// (saturating: never below 0).
    fn add_size(&self, old: u64, new: u64) {
        if new > old {
            self.logical_bytes.fetch_add(new - old, Ordering::Relaxed);
        } else if old > new {
            self.logical_bytes.try_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some(cur.saturating_sub(old - new))
            }).ok();
        }
    }

    /// Put `meta` as a new inode in the overlay: number `at`
    /// (`AlreadyExists` if the overlay or the tree has it; a number whose
    /// delete is still pending is free; new numbers are above it
    /// afterwards), or a new number. The number is taken and the inode
    /// written under `inode_alloc`, so no number is given twice. For `at`,
    /// the tree is probed with no lock held, then checked under
    /// `inode_alloc` and the overlay shard lock with the generation of the
    /// probe (`MapTree::modify`); a flush or commit between them retries.
    fn insert_inode(&self, at: Option<InodeId>, meta: &InodeMeta) -> Result<InodeId, MetaError> {
        let mut m = meta.clone();
        let size = m.size;
        let ino = match at {
            None => {
                let mut alloc = self.inode_alloc.lock();
                let ino = alloc.allocate_ino();
                m.ino = ino;
                self.inodes.write(ino, Some(m));
                ino
            }
            Some(ino) => {
                m.ino = ino;
                let mut m = Some(m);
                loop {
                    let probe = self.inodes.read_with_generation(&self.trees, &ino)?;
                    #[cfg(test)]
                    self.inodes.run_read_hook();
                    let mut alloc = self.inode_alloc.lock();
                    let done = self.inodes.modify(ino, Some(probe), |cur| match cur {
                        Some(_) => (None, Err(MetaError::AlreadyExists(ino))),
                        None => (Some(m.take()), Ok(())),
                    });
                    match done {
                        Some(Ok(())) => {
                            if alloc.next_ino() <= ino {
                                alloc.set_next_ino(ino.saturating_add(1));
                            }
                            break ino;
                        }
                        Some(Err(e)) => return Err(e),
                        // The tree moved after the probe: probe again,
                        // with no lock held.
                        None => drop(alloc),
                    }
                }
            }
        };
        self.add_size(0, size);
        self.inode_count.fetch_add(1, Ordering::Relaxed);
        self.flush_trees();
        Ok(ino)
    }

    /// `create_directory` with number `at`, or a new number.
    fn make_directory(
        &self,
        parent_ino: InodeId,
        name: &str,
        at: Option<InodeId>,
        meta: &InodeMeta,
    ) -> Result<InodeId, MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        // Validate parent exists and is a directory
        check_name(name)?;
        if name == "." || name == ".." {
            return Err(MetaError::InvalidName(name.to_string()));
        }
        let parent_meta = self.get_inode(parent_ino)?;
        if parent_meta.mode & S_IFMT != S_IFDIR {
            return Err(MetaError::NotADirectory(parent_ino));
        }
        self.check_dir(parent_ino)?;
        let mut dir_meta = meta.clone();
        // The type is a directory: replace any other type bits (an OR of
        // S_IFDIR into S_IFREG would give S_IFSOCK).
        dir_meta.mode = (dir_meta.mode & !S_IFMT) | S_IFDIR;
        // Take the number first; `inode_alloc` is released before the parent
        // directory is read or changed.
        let ino = self.insert_inode(at, &dir_meta)?;
        // The `.` and `..` of the new directory, then its name in the parent
        // (a lookup that finds the name finds a directory): if the name
        // already exists, the new inode and its entries go again.
        self.dirs.write(entry_key(ino, "."), Some(DirValue { ino, kind: KIND_DIR }));
        self.dirs.write(entry_key(ino, ".."), Some(DirValue { ino: parent_ino, kind: KIND_DIR }));
        if let Err(e) = self.add_entry(parent_ino, name, DirValue { ino, kind: KIND_DIR }) {
            if let Err(d) = self.delete_inode(ino) {
                tracing::warn!("undo of directory {ino}: delete failed: {d}");
            }
            return Err(e);
        }
        // The parent gains a link (the ".." of the new directory).
        self.modify_inode(parent_ino, |m| m.nlinks += 1)?;
        Ok(ino)
    }

    /// A node writer for one hot-path call (no lock held); give it back to
    /// `kept` after the puts.
    fn writer(&self) -> NodeWriter {
        NodeWriter::new(Arc::clone(&self.cs))
    }

    /// Node reads with no lock held.
    fn reader(&self) -> NodeReader {
        NodeReader(Arc::clone(&self.cs))
    }

    /// Count the puts of `w` for the next commit sync, and keep its first
    /// put error (the next commit returns it).
    fn kept(&self, mut w: NodeWriter) {
        self.unsynced_puts.fetch_add(w.puts(), Ordering::Relaxed);
        if let Err(e) = w.result() {
            let mut k = self.put_error.lock();
            if k.is_none() {
                *k = Some(e);
            }
        }
    }

    /// For a commit that syncs the chunk store next: the put error kept
    /// since the last commit, else the hot-path puts count as synced.
    fn begin_put_sync(&self) -> std::io::Result<()> {
        if let Some(e) = self.put_error.lock().take() {
            return Err(e);
        }
        self.unsynced_puts.store(0, Ordering::Relaxed);
        Ok(())
    }

    /// The write log, if any (a clone: no lock is held while it works).
    fn wal_handle(&self) -> Option<Arc<dyn WalStrategy>> {
        self.wal.lock().as_ref().map(Arc::clone)
    }

    /// Make the next `finish_commit` stop with an error at `at`, as a crash
    /// there would (for crash tests: nothing after that point reaches disk).
    #[doc(hidden)]
    pub fn test_fail_next_commit_at(&self, at: CommitFault) {
        self.commit_fault.store(at as u8, Ordering::SeqCst);
    }

    /// Flush a map tree on the hot path at `n` dirty entries instead of
    /// `TREE_FLUSH` (integration tests build the library without `cfg(test)`,
    /// where the limit is 16,384).
    #[doc(hidden)]
    pub fn test_set_tree_flush(&self, n: usize) {
        self.tree_flush.store(n.max(1), Ordering::Relaxed);
    }

    /// Make the next hot-path flush of the manifest tree fail (its entries
    /// are requeued and the next commit fails with the error).
    #[doc(hidden)]
    pub fn test_fail_next_flush(&self) {
        self.test_fail_next_flush_of(TestTree::Manifest);
    }

    /// `test_fail_next_flush` for the map tree `tree`.
    #[doc(hidden)]
    pub fn test_fail_next_flush_of(&self, tree: TestTree) {
        match tree {
            TestTree::Inode => self.inodes.fail_next_flush(),
            TestTree::Dir => self.dirs.fail_next_flush(),
            TestTree::Manifest => self.manifest.fail_next_flush(),
            TestTree::Xattr => self.xattrs.fail_next_flush(),
            TestTree::Refcount => self.refcounts.fail_next_flush(),
        }
    }

    /// Run `f` in every flush of the manifest tree, between the install of
    /// the new root and the settle of the overlay (with the apply lock held).
    #[doc(hidden)]
    pub fn test_set_flush_hook(&self, f: impl Fn() + Send + Sync + 'static) {
        self.test_set_flush_hook_of(TestTree::Manifest, Some(Arc::new(f)));
    }

    /// Remove the hook of `test_set_flush_hook`.
    #[doc(hidden)]
    pub fn test_clear_flush_hook(&self) {
        self.test_set_flush_hook_of(TestTree::Manifest, None);
    }

    /// `test_set_flush_hook` for the map tree `tree`; `None` removes it.
    #[doc(hidden)]
    pub fn test_set_flush_hook_of(&self, tree: TestTree, f: Option<Arc<dyn Fn() + Send + Sync>>) {
        match tree {
            TestTree::Inode => self.inodes.set_flush_hook(f),
            TestTree::Dir => self.dirs.set_flush_hook(f),
            TestTree::Manifest => self.manifest.set_flush_hook(f),
            TestTree::Xattr => self.xattrs.set_flush_hook(f),
            TestTree::Refcount => self.refcounts.set_flush_hook(f),
        }
    }

    fn injected_fault(&self, at: CommitFault) -> Result<(), MetaError> {
        if self.commit_fault.compare_exchange(at as u8, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            return Err(MetaError::Corrupted(format!("injected commit fault {at:?}")));
        }
        Ok(())
    }

    /// Wait until no commit is between `begin_commit` and the end of
    /// `finish_commit`.
    pub fn wait_for_commit(&self) {
        drop(self.commit_lock.lock());
    }

    /// A commit that took the overlays failed (or was dropped). What it
    /// took is dirty again, so the next commit writes it.
    /// `trees_installed`: the commit already installed the roots of the map
    /// trees (their edits are in the working roots, nothing to requeue, and
    /// the prepared state ended). Every map with an overlay is requeued here:
    /// plans that add a tree add it to this function.
    fn requeue_all(&self, trees_installed: bool) {
        if !trees_installed {
            self.manifest.requeue();
            self.refcounts.requeue();
            self.xattrs.requeue();
            self.inodes.requeue();
            self.dirs.requeue();
            self.end_prepared();
        }
    }

    /// End the prepared state of a commit (flushes may run again).
    fn end_prepared(&self) {
        let _apply = self.apply_lock.lock();
        self.prepared.store(false, Ordering::Relaxed);
    }

    /// Hot path, with no store lock held: flush each map tree that has
    /// enough dirty entries, all under one `apply_lock` hold. Skipped while
    /// another flush runs or a commit is prepared (the commit takes the
    /// entries). A failed apply leaves the entries dirty and fails the next
    /// commit.
    fn flush_trees(&self) {
        let limit = self.tree_flush.load(Ordering::Relaxed);
        if self.manifest.dirty() < limit
            && self.refcounts.dirty() < limit
            && self.xattrs.dirty() < limit
            && self.inodes.dirty() < limit
            && self.dirs.dirty() < limit
        {
            return;
        }
        let Some(apply) = self.apply_lock.try_lock() else { return };
        if self.prepared.load(Ordering::Relaxed) {
            return;
        }
        let mut results = Vec::with_capacity(5);
        if self.manifest.dirty() >= limit {
            results.push(self.manifest.flush(&self.trees, &apply));
        }
        if self.refcounts.dirty() >= limit {
            results.push(self.refcounts.flush(&self.trees, &apply));
        }
        if self.xattrs.dirty() >= limit {
            results.push(self.xattrs.flush(&self.trees, &apply));
        }
        if self.inodes.dirty() >= limit {
            results.push(self.inodes.flush(&self.trees, &apply));
        }
        if self.dirs.dirty() >= limit {
            results.push(self.dirs.flush(&self.trees, &apply));
        }
        for r in results {
            match r {
                Ok(Some(stats)) => {
                    self.unsynced_puts.fetch_add(stats.nodes_written, Ordering::Relaxed);
                }
                Ok(None) => {}
                Err(e) => {
                    let mut k = self.put_error.lock();
                    if k.is_none() {
                        *k = Some(std::io::Error::other(e.to_string()));
                    }
                }
            }
        }
    }

    /// First half of a commit (#108), run while no request changes the store
    /// (the file system holds its commit gate exclusively): take the edits
    /// of every map tree, and cut the write log
    /// (`WalStrategy::cut`), so requests after this go to the next
    /// generation. Fast: no node is written and nothing is synced. Waits for
    /// a commit still in `finish_commit`.
    pub fn begin_commit(&self) -> Result<PreparedCommit<'_>, MetaError> {
        self.begin_commit_with(None)
    }

    /// [`begin_commit`](Self::begin_commit) with the message of the commit
    /// object. A message over [`MAX_MESSAGE`] bytes is refused before
    /// anything is taken (the encoder asserts the limit); an empty message is
    /// no message. The message is dropped when the tree does not change.
    pub fn begin_commit_with(&self, message: Option<String>) -> Result<PreparedCommit<'_>, MetaError> {
        if let Some(m) = &message
            && m.len() > MAX_MESSAGE
        {
            return Err(MetaError::Corrupted(format!(
                "commit refused: the message is {} bytes; a commit message is at most {MAX_MESSAGE} bytes",
                m.len()
            )));
        }
        let message = message.filter(|m| !m.is_empty());
        let started = std::time::Instant::now();
        let serial = self.commit_lock.lock();
        // A store loaded from a root with no registry attached: its root
        // record would carry an empty registry and drop every ref.
        if self.wal_handle().is_some() && self.refs.lock().needs_attach {
            return Err(MetaError::Corrupted(
                "commit refused: the store was loaded from a root and has no registry attached".into(),
            ));
        }
        // Wait out a running tree flush, and stop new ones until the roots of
        // this commit are installed. The lock is not held across the cut: the
        // cut takes locks of the file system that rank below it.
        {
            let _apply = self.apply_lock.lock();
            self.prepared.store(true, Ordering::Relaxed);
        }
        let wal = self.wal_handle();
        // The log first: if it cannot cut, nothing has changed.
        let cut = match &wal {
            Some(w) => match w.cut() {
                Ok(c) => c,
                Err(e) => {
                    self.end_prepared();
                    return Err(MetaError::Corrupted(format!("commit: write-log cut failed: {e}")));
                }
            },
            None => None,
        };
        if cut.is_some_and(|c| c.old_failed) {
            self.wal_fail_seq.fetch_add(1, Ordering::SeqCst);
        }
        // Failures up to here are of records before the cut: the root of
        // this commit holds their requests. Later ones are not cleared by it.
        let fail_seq = self.wal_fail_seq.load(Ordering::SeqCst);
        let changes = self.changes.load(Ordering::Relaxed);
        let (inode_root, inodes) = self.inodes.take_for_commit();
        let (dir_root, dirs) = self.dirs.take_for_commit();
        let (manifest_root, manifest) = self.manifest.take_for_commit();
        // After the takes (IN-01).
        let next_ino = self.inode_alloc.lock().next_ino();
        let (refcount_root, refcounts) = self.refcounts.take_for_commit();
        let (xattr_root, xattrs) = self.xattrs.take_for_commit();
        Ok(PreparedCommit {
            _serial: serial,
            store: self,
            done: false,
            installed: false,
            changes,
            fail_seq,
            next_ino,
            manifest_root,
            manifest,
            refcount_root,
            refcounts,
            xattr_root,
            xattrs,
            inode_root,
            inodes,
            dir_root,
            dirs,
            logical_bytes: self.logical_bytes.load(Ordering::Relaxed),
            inode_count: self.inode_count.load(Ordering::Relaxed),
            wal,
            cut,
            begin_ms: started.elapsed().as_secs_f64() * 1000.0,
            message,
        })
    }

    /// Second half of a commit (#108); requests may run meanwhile. Writes
    /// the nodes of `p`, syncs the chunk store, then logs the root
    /// (`WalStrategy::install_root`). Takes no store lock across a write
    /// or a sync of more than one node. On an error before the install, the
    /// edits that `p` took are dirty again.
    pub fn finish_commit(&self, p: PreparedCommit<'_>) -> Result<ObjectKey, MetaError> {
        self.finish_commit_outcome(p).map(|o| o.root)
    }

    /// [`finish_commit`](Self::finish_commit) that returns what the commit
    /// did: its root, its head commit and whether it wrote a commit object.
    pub fn finish_commit_outcome(&self, mut p: PreparedCommit<'_>) -> Result<CommitOutcome, MetaError> {
        let r = self.finish_inner(&mut p);
        p.done = r.is_ok();
        r
    }

    fn finish_inner(&self, p: &mut PreparedCommit<'_>) -> Result<CommitOutcome, MetaError> {
        let finish_started = std::time::Instant::now();
        // A dropped refcount change: the trees lack it, so no root may be
        // installed (the edits of `p` are dirty again).
        if let Some(e) = self.refcount_error.lock().clone() {
            return Err(MetaError::Corrupted(format!("commit: a refcount change was lost ({e}); reload the store")));
        }
        let cs = Arc::clone(&self.cs);
        let mut w = NodeWriter::new(Arc::clone(&cs));

        // Serialize the state into a root record (layout: `root_rec`):
        //   root_dir_ino (u64), next_ino (u64), the keys of the
        //   inode, dir, manifest, xattr and refcount maps, logical_bytes (u64)
        //   and inode_count (u64).
        let next_ino = p.next_ino;
        // The map trees: the taken edits on the cut roots (no flush ran
        // since the cut, so the cut roots are still the working roots).
        let (manifest_root, manifest_apply) = self.manifest.apply_batch(&self.trees, &p.manifest_root, &p.manifest)?;
        let (refcount_root, refcount_apply) = self.refcounts.apply_batch(&self.trees, &p.refcount_root, &p.refcounts)?;
        let (xattr_root, xattr_apply) = self.xattrs.apply_batch(&self.trees, &p.xattr_root, &p.xattrs)?;
        let (inode_root, inode_apply) = self.inodes.apply_batch(&self.trees, &p.inode_root, &p.inodes)?;
        let (dir_root, dir_apply) = self.dirs.apply_batch(&self.trees, &p.dir_root, &p.dirs)?;
        let tree_stats = |name: &'static str, root: &chunk_store::ObjectId, apply: prolly::ApplyStats| {
            let ctx = self.trees.ctx();
            let tree_err = |e| crate::pmap::tree_err(name, e);
            Ok::<_, MetaError>(TreeStats {
                name,
                height: prolly::height(&ctx, root).map_err(tree_err)?,
                entries: prolly::count(&ctx, root).map_err(tree_err)?,
                apply,
            })
        };
        let manifest_stats = tree_stats("manifest_data", &manifest_root, manifest_apply)?;
        let refcount_stats = tree_stats("refcounts", &refcount_root, refcount_apply)?;
        let xattr_stats = tree_stats("xattr_data", &xattr_root, xattr_apply)?;
        let inode_stats = tree_stats("inode_data", &inode_root, inode_apply)?;
        let dir_stats = tree_stats("dir_data", &dir_root, dir_apply)?;
        self.injected_fault(CommitFault::AfterApply)?;
        let inode_data_digest = crate::store_io::to_key(inode_root);
        let dir_data_digest = crate::store_io::to_key(dir_root);
        let manifest_data_digest = crate::store_io::to_key(manifest_root);
        let xattr_data_digest = crate::store_io::to_key(xattr_root);
        let refcount_data_digest = crate::store_io::to_key(refcount_root);

        let mut root_bytes = Vec::with_capacity(root_rec::SIZE);
        // root_dir_ino: always 1
        root_bytes.extend_from_slice(&1u64.to_le_bytes());
        root_bytes.extend_from_slice(&next_ino.to_le_bytes());
        for d in [&inode_data_digest, &dir_data_digest, &manifest_data_digest,
                  &xattr_data_digest, &refcount_data_digest] {
            put_digest(&mut root_bytes, d);
        }
        // logical_bytes + inode_count: without them, loading would read every
        // inode record just to sum the sizes (O(files) reads).
        root_bytes.extend_from_slice(&p.logical_bytes.to_le_bytes());
        root_bytes.extend_from_slice(&p.inode_count.to_le_bytes());
        assert_eq!(root_bytes.len(), root_rec::SIZE, "root record size");
        let root_digest = w.put_kind(crate::kinds::K_ROOT, &root_bytes);
        // The commit object goes in with the nodes, so the syncs below make
        // it durable before the root record that names it. When the tree is
        // the tree of the head commit (CMT-02), there is no new commit object
        // and the head stays; the root record is still installed, so the log
        // generation closes and the older segments go.
        let (owner, commit_key, commit_time, parent) = {
            let r = self.refs.lock();
            match r.head {
                Some((c, t)) if t == root_digest => (r.owner, c, None, None),
                head => {
                    let commit = Commit {
                        tree: root_digest,
                        parents: head.map(|(c, _)| c).into_iter().collect(),
                        time: self.now_secs(),
                        node: r.node_id,
                        message: p.message.take(),
                    };
                    let owner = r.owner;
                    drop(r);
                    let parent = commit.parents.first().copied();
                    (owner, write_commit(&mut w, &commit), Some(commit.time), parent)
                }
            }
        };
        // `commit_lock` (`_serial`) is held from the cut to here, and every
        // registry change takes it: this copy is the registry of the root
        // record, and the live registry becomes it once the root is logged.
        // A changing commit moves the owner ref to the new commit in the same
        // checkpoint, so the head and the owner ref never disagree.
        let mut registry = self.refs.lock().registry.clone();
        // Every root record carries the commit time in the high-water time
        // (an unchanged-tree commit too), so the highest time the registry
        // has seen survives a reload and never goes down.
        registry.note_time(commit_time.unwrap_or_else(|| self.now_secs()));
        if let Some(time) = commit_time
            && owner != RefId::NIL
        {
            let entry = match registry.get(&owner) {
                Some(e) => RefEntry { target: commit_key, ..e.clone() },
                None => RefEntry {
                    id: owner,
                    kind: RefKind::Branch,
                    target: commit_key,
                    created_at: time,
                    parent: None,
                    props: Default::default(),
                },
            };
            registry.apply_put(entry);
        }
        w.result().map_err(|e| MetaError::Corrupted(format!("commit: node write failed: {e}")))?;
        self.injected_fault(CommitFault::AfterCommitObject)?;
        self.injected_fault(CommitFault::BeforeSync)?;

        // The trees get their new roots, and flushes may run again.
        {
            let apply = self.apply_lock.lock();
            self.manifest.install_and_settle(manifest_root, &p.manifest, &apply);
            self.refcounts.install_and_settle(refcount_root, &p.refcounts, &apply);
            self.xattrs.install_and_settle(xattr_root, &p.xattrs, &apply);
            self.inodes.install_and_settle(inode_root, &p.inodes, &apply);
            self.dirs.install_and_settle(dir_root, &p.dirs, &apply);
            p.installed = true;
            self.prepared.store(false, Ordering::Relaxed);
        }

        self.injected_fault(CommitFault::AfterInstall)?;
        let presync_ms = p.begin_ms + finish_started.elapsed().as_secs_f64() * 1000.0;
        // Make every object written since the last commit durable before the
        // root that refers to them is logged: after that, log rotation deletes
        // the segments whose records hold the same data (#20). A put error of
        // a request since the last commit fails the commit too: hot-path puts
        // (kept in the store) and puts of other `StoreIo` users.
        self.begin_put_sync()
            .map_err(|e| MetaError::Corrupted(format!("commit: object sync failed: {e}")))?;
        lock_stats::lock(&self.io, Site::Io).begin_commit_sync()
            .map_err(|e| MetaError::Corrupted(format!("commit: object sync failed: {e}")))?;
        cs.sync().map_err(|e| MetaError::Corrupted(format!("commit: object sync failed: {e}")))?;
        self.injected_fault(CommitFault::BeforePreRootSync)?;
        // The file content that the root refers to must be durable too.
        let pre = self.pre_root_sync.lock().clone();
        if let Some(f) = pre {
            f().map_err(|e| MetaError::Corrupted(format!("commit: content sync failed: {e}")))?;
        }

        self.injected_fault(CommitFault::BeforeRoot)?;
        // Commit the head only now, after all nodes are durable (crash-safe
        // ordering): a crash before it leaves the last head plus the log.
        if let Some(wal) = &p.wal {
            match &p.cut {
                Some(cut) => {
                    // The registry goes into every head record: the head is the
                    // one object that holds the refs.
                    let head = HeadRecord { owner, commit: Some(commit_key), root: root_digest, checkpoint: registry.encode_checkpoint() };
                    let head_id = cs
                        .put_kind(crate::kinds::K_HEAD, &head.encode())
                        .map_err(|e| MetaError::Corrupted(format!("commit: head write failed: {e}")))?;
                    wal.commit_head(cut, &cs, head_id, &[])
                        .map_err(|e| MetaError::Corrupted(format!("commit: head write failed: {e}")))?;
                    self.wal_fail_cleared.fetch_max(p.fail_seq, Ordering::SeqCst);
                }
                // A log with no generations (`cut` gave None) has no journal, so
                // there is no head to write. The commit still puts every request
                // into its tree, so a failure of the log up to the cut ends here.
                None => {
                    self.wal_fail_cleared.fetch_max(p.fail_seq, Ordering::SeqCst);
                }
            }
        }

        // The online-GC skip compares this root (`current_root`).
        *self.last_root.lock() = Some(root_digest);
        {
            let mut r = self.refs.lock();
            r.head = Some((commit_key, root_digest));
            // `note_time` takes only the `refs` lock: one that ran since the
            // copy above must not be lost, the high-water time never goes down.
            registry.note_time(r.registry.high_water());
            r.registry = registry;
        }
        self.committed_changes.store(p.changes, Ordering::Relaxed);
        let trees = vec![manifest_stats, refcount_stats, xattr_stats, inode_stats, dir_stats];
        let stats = CommitStats {
            nodes_read: trees.iter().map(|t| t.apply.nodes_read).sum(),
            nodes_written: trees.iter().map(|t| t.apply.nodes_written).sum::<u64>() + 1,
            bytes_written: trees.iter().map(|t| t.apply.bytes_written).sum::<u64>() + root_rec::SIZE as u64,
            cache_hits: trees.iter().map(|t| t.apply.cache_hits).sum(),
            presync_ms,
            trees,
        };
        *self.last_stats.lock() = stats;
        Ok(CommitOutcome { root: root_digest, commit: commit_key, new: commit_time.is_some(), parent })
    }

    /// The work of the last successful commit (all zero before the first).
    pub fn last_commit_stats(&self) -> CommitStats {
        self.last_stats.lock().clone()
    }

    /// True if a mutation happened after the last `commit()`.
    pub fn has_uncommitted_changes(&self) -> bool {
        self.changes.load(Ordering::Relaxed) != self.committed_changes.load(Ordering::Relaxed)
    }

    pub fn current_root(&self) -> Option<ObjectKey> {
        *self.last_root.lock()
    }

    /// Put a ref (or replace the ref with the same id), durable before this
    /// returns: the `RefPut` record is written and synced under every `--wal`
    /// strategy (D1). Takes `commit_lock`, so it waits for a running commit and
    /// never lands between a cut and its root segment. Refused, and nothing
    /// changes, when the write log is marked failed or the entry does not fit
    /// the checkpoint. Refused with no write log (`NoWriteLog`) and on a
    /// store loaded from a root that is not attached (`NotAttached`).
    ///
    /// The owner ref may only be put at the head commit (`OwnerRef`). The
    /// target must be a commit object of the store (`NotACommit`).
    ///
    /// While a GC runs (`ChunkStore::gc_state`), a target that is the head
    /// commit or the target of a ref in the registry is made as always: its
    /// objects are roots of the GC, or were put during it. Any other target (a
    /// raw commit hash) is refused with `GcRunning`: the GC took its roots
    /// before this ref, and a sweep may delete part of the commit's state.
    /// The check runs under `commit_lock`; retry after the GC. Such a target
    /// is verified with no lock and published only if no GC began meanwhile;
    /// if a GC began during each of two verifies and none runs now, the
    /// error is `GcChangedDuringVerify` (retry later).
    ///
    /// Never call this (or `del_ref`) from inside a commit: `commit_lock` is
    /// `Rank::Rename` and a second take panics in debug builds.
    pub fn put_ref(&self, entry: RefEntry) -> Result<(), RefChangeError> {
        entry.validate().map_err(|e| MetaError::Corrupted(format!("registry change refused: {e}")))?;
        // A commit object never changes, so it is read before the lock.
        let name = entry.props.get("name").cloned();
        let commit = read_commit(&mut self.reader(), &entry.target).map_err(|e| RefChangeError::NotACommit {
            id: entry.id,
            name: name.clone(),
            target: entry.target,
            reason: e.to_string(),
        })?;
        let record = WalEntry::RefPut(entry.encode());
        // Protocol C. A target that the head or a ref names is safe: it is
        // published as it is. Any other target is verified with no lock held
        // and published only if no GC began or ran since (`gc_state` equal to
        // the state read before the verify). The start of a GC comes before the
        // `commit_cut` of that GC, which takes `commit_lock`; so a recheck
        // under `commit_lock` that sees the same state either publishes
        // before the capture of that GC or sees the GC. A changed state
        // gives one more verify, then `GcRunning` (a GC runs) or
        // `GcChangedDuringVerify` (none runs now).
        let gc_running = || RefChangeError::GcRunning { id: entry.id, name: name.clone(), target: entry.target };
        let mut verified: Option<chunk_store::GcState> = None;
        let mut verifies = 0u8;
        loop {
            {
                let _serial = self.commit_lock.lock();
                let named = self.put_checks(&entry)?;
                // `refs` is released: the state probe takes the chunk-store lock.
                if named || verified.is_some_and(|s0| self.cs.gc_state() == s0) {
                    return self.publish_put(&record, entry);
                }
            }
            if verifies == 2 {
                // The retry limit. Say what happened: a GC still runs, or
                // the state changed during the verify and no GC runs now.
                if self.cs.gc_state().active {
                    return Err(gc_running());
                }
                return Err(RefChangeError::GcChangedDuringVerify { id: entry.id, name: name.clone(), target: entry.target });
            }
            let s0 = self.cs.gc_state();
            if s0.active {
                return Err(gc_running());
            }
            crate::gc::verify_closure(&self.cs, &entry.target, &commit.tree).map_err(|e| match e {
                // A read I/O error or a store wait timeout: the store was
                // busy or failed, the target is not known to be lost.
                MetaError::Io(e) => RefChangeError::Store(MetaError::Io(e)),
                e => RefChangeError::TargetUnresolved { id: entry.id, name: name.clone(), target: entry.target, reason: e.to_string() },
            })?;
            let hook = self.ref_verify_hook.lock().clone();
            if let Some(hook) = hook {
                hook();
            }
            verified = Some(s0);
            verifies += 1;
        }
    }

    /// Put a ref whose target is a commit that the caller made just now,
    /// durable before this returns (as `put_ref`): the fresh-target form of
    /// protocol C (research F1, phase 35), for `root create` during a GC.
    ///
    /// Precondition: every object that `entry.target` reaches was put (a new
    /// write or a dedup hit) after the caller read `s0` with
    /// `ChunkStore::gc_state`. So there is no verify walk.
    ///
    /// Under `commit_lock`, the ref is published when its target is the head
    /// or the target of a ref (as `put_ref`), or when `gc_state()` still
    /// equals `s0`. This is safe:
    /// - A GC ran at `s0`, and it is the same run now (`begun` did not
    ///   change). Each object of the target was put after the start of
    ///   that run, and a put (also a dedup hit) goes to its touched set, so
    ///   its sweep keeps the object. The next GC sees the ref (below).
    /// - No GC ran at `s0`, and none began. A later GC start comes after
    ///   this check, and the `commit_cut` of that GC waits for
    ///   `commit_lock`; its capture of the registry then has the ref.
    /// - A partitioned GC starts once for each part, so a part
    ///   that begins after `s0` changes `begun`, and the publish is refused.
    ///
    /// Else nothing changes, and the error is `GcRunning` when a GC runs now,
    /// `GcChangedDuringVerify` when none runs: the caller makes the commit
    /// again with a new `s0`. The other refusals are those of `put_ref`. The
    /// verify hook (`test_set_ref_verify_hook`) runs once, with no lock held,
    /// before `commit_lock`.
    pub fn put_ref_fresh(&self, entry: RefEntry, s0: chunk_store::GcState) -> Result<(), RefChangeError> {
        entry.validate().map_err(|e| MetaError::Corrupted(format!("registry change refused: {e}")))?;
        let name = entry.props.get("name").cloned();
        read_commit(&mut self.reader(), &entry.target).map_err(|e| RefChangeError::NotACommit {
            id: entry.id,
            name: name.clone(),
            target: entry.target,
            reason: e.to_string(),
        })?;
        let record = WalEntry::RefPut(entry.encode());
        let hook = self.ref_verify_hook.lock().clone();
        if let Some(hook) = hook {
            hook();
        }
        let _serial = self.commit_lock.lock();
        let named = self.put_checks(&entry)?;
        // `refs` is released: the state probe takes the chunk-store lock.
        let now = self.cs.gc_state();
        if named || now == s0 {
            return self.publish_put(&record, entry);
        }
        if now.active {
            return Err(RefChangeError::GcRunning { id: entry.id, name, target: entry.target });
        }
        Err(RefChangeError::GcChangedDuringVerify { id: entry.id, name, target: entry.target })
    }

    /// The checks of a put of `entry`, with `commit_lock` held: the owner
    /// ref, the ref count and the checkpoint size. Returns true when the
    /// head or a ref names the target.
    fn put_checks(&self, entry: &RefEntry) -> Result<bool, RefChangeError> {
        let r = self.refs.lock();
        let named = r.head.map(|(c, _)| c) == Some(entry.target) || r.registry.iter().any(|e| e.target == entry.target);
        if r.owner != RefId::NIL && entry.id == r.owner && r.head.map(|(c, _)| c) != Some(entry.target) {
            return Err(RefChangeError::OwnerRef(entry.id));
        }
        // The head record carries the whole checkpoint: it must fit one
        // engine object (review WR-04).
        let old = r.registry.get(&entry.id);
        if old.is_none() && r.registry.len() >= MAX_REFS {
            return Err(RefChangeError::TooManyRefs { max: MAX_REFS });
        }
        let len = r.registry.checkpoint_len() - old.map_or(0, |e| 4 + e.encoded_len()) + 4 + entry.encoded_len();
        if len > MAX_CHECKPOINT_BYTES - CHECKPOINT_MARGIN {
            return Err(RefChangeError::CheckpointTooLarge { len, max: MAX_CHECKPOINT_BYTES - CHECKPOINT_MARGIN });
        }
        Ok(named)
    }

    /// Write the `RefPut` `record` of `entry` and apply it, with
    /// `commit_lock` held and `refs` released.
    fn publish_put(&self, record: &WalEntry, entry: RefEntry) -> Result<(), RefChangeError> {
        self.log_registry_change(record)?;
        let mut r = self.refs.lock();
        r.registry.apply_put(entry);
        r.epoch += 1;
        Ok(())
    }

    /// Change the ref `id` with `f`, durable before this returns (one synced
    /// `RefPut`, as `put_ref`), and return the new entry. Under `commit_lock`,
    /// `f` gets a copy of the entry that the registry has at the write. So a
    /// commit that moved the owner ref after the caller looked cannot make
    /// the change fail with `OwnerRef` (research F12, phase 35): use it for a
    /// change of the properties or the kind of a ref.
    ///
    /// Refused, and nothing changes: no ref `id` (`NoRef`); an error of `f`
    /// (`Refused`, with the text of `f`); a change of the target; an entry
    /// that does not validate or does not fit the checkpoint; and every
    /// refusal of the write (see `put_ref`). The target stays the target
    /// that the registry has, so the ref names state that a ref names
    /// already: no GC check and no closure walk is needed.
    ///
    /// Never call this from inside a commit (see `put_ref`), and never from
    /// `f`: `f` runs with `commit_lock` and the registry lock held.
    pub fn update_ref(&self, id: &RefId, f: impl FnOnce(&mut RefEntry) -> Result<(), String>) -> Result<RefEntry, RefChangeError> {
        let _serial = self.commit_lock.lock();
        let entry = {
            let r = self.refs.lock();
            let old = r.registry.get(id).ok_or(RefChangeError::NoRef(*id))?;
            let mut entry = old.clone();
            f(&mut entry).map_err(RefChangeError::Refused)?;
            if entry.id != *id || entry.target != old.target {
                return Err(RefChangeError::Refused(format!("registry change refused: ref {id}: update_ref does not change the target of a ref")));
            }
            entry.validate().map_err(|e| MetaError::Corrupted(format!("registry change refused: {e}")))?;
            let len = r.registry.checkpoint_len() - (4 + old.encoded_len()) + 4 + entry.encoded_len();
            if len > MAX_CHECKPOINT_BYTES {
                return Err(RefChangeError::CheckpointTooLarge { len, max: MAX_CHECKPOINT_BYTES });
            }
            entry
        };
        // `refs` is released: the write takes it.
        self.log_registry_change(&WalEntry::RefPut(entry.encode()))?;
        let mut r = self.refs.lock();
        r.registry.apply_put(entry.clone());
        r.epoch += 1;
        Ok(entry)
    }

    /// Delete a ref, durable before this returns (see `put_ref`). Returns
    /// whether the ref was present. The owner ref (`OwnerRef`) and the
    /// default ref (`DefaultRef`) are not deleted.
    pub fn del_ref(&self, id: &RefId) -> Result<bool, RefChangeError> {
        let record = WalEntry::RefDel(*id);
        let _serial = self.commit_lock.lock();
        {
            let r = self.refs.lock();
            if r.owner != RefId::NIL && *id == r.owner {
                return Err(RefChangeError::OwnerRef(*id));
            }
            if r.registry.default_ref() == Some(*id) {
                return Err(RefChangeError::DefaultRef(*id));
            }
        }
        self.log_registry_change(&record)?;
        let mut r = self.refs.lock();
        r.epoch += 1;
        Ok(r.registry.apply_del(id))
    }

    /// The write of a registry record, with `commit_lock` held. A failed
    /// append or sync marks the log failed, as a failed request record does:
    /// its tail may not be readable, and the next commit is the way back.
    /// After a failed sync the record may still be on disk: the change may
    /// or may not survive a crash before the next commit.
    fn log_registry_change(&self, record: &WalEntry) -> Result<(), RefChangeError> {
        if self.refs.lock().needs_attach {
            return Err(RefChangeError::NotAttached);
        }
        let Some(w) = self.wal_handle() else {
            return Err(RefChangeError::NoWriteLog);
        };
        if self.wal_fail_seq.load(Ordering::SeqCst) != self.wal_fail_cleared.load(Ordering::SeqCst) {
            return Err(MetaError::Corrupted(
                "registry change refused: an earlier write-log append failed; nothing is durable until the next commit".into(),
            ).into());
        }
        if let Err(e) = w.log_durable(record) {
            self.note_wal_failure(&e);
            return Err(MetaError::Corrupted(format!("registry change not written: {e}")).into());
        }
        Ok(())
    }

    /// A copy of the registry.
    pub fn registry(&self) -> Registry {
        self.refs.lock().registry.clone()
    }

    /// Grows by 1 on every `put_ref` and `del_ref`.
    pub fn registry_epoch(&self) -> u64 {
        self.refs.lock().epoch
    }

    /// The high-water time of the registry, in Unix seconds: the highest time
    /// it has seen (see `Registry::high_water`).
    pub fn high_water(&self) -> u64 {
        self.refs.lock().registry.high_water()
    }

    /// Raise the high-water time to `t` when `t` is larger. The expiry pass
    /// calls it with its `now`. It becomes durable at the next commit; no
    /// record is written here.
    pub fn note_time(&self, t: u64) {
        self.refs.lock().registry.note_time(t);
    }

    /// The ref this store is attached to as its owner; `RefId::NIL` for a
    /// store made by `new` that has not been attached.
    pub fn owner(&self) -> RefId {
        self.refs.lock().owner
    }

    /// The head commit: the commit object of the last commit (or of the
    /// head this store was attached to). `None` before the first commit of
    /// a detached store.
    pub fn head_commit(&self) -> Option<ObjectKey> {
        self.refs.lock().head.map(|(c, _)| c)
    }

    /// The GC roots of the live store: every ref of the registry and the head
    /// commit (see `Registry::gc_roots`). The registry and the head are
    /// copied under the `refs` lock; the commit objects are read after it is
    /// released, so no I/O runs under the lock. An error (a registry commit
    /// that is missing or does not decode) means no GC may run.
    pub fn gc_roots(&self) -> Result<crate::gc::GcRoots, MetaError> {
        let c = self.gc_capture();
        self.gc_roots_from(&c.registry, &c)
    }

    /// Copy the registry, the head and the registry epoch under the `refs`
    /// lock. No I/O. The online GC calls it inside its gate hold, after
    /// `commit_cut`, so the copy is ordered after every `put_ref` that passed
    /// its GC recheck before the GC began. The head tree and the epoch are
    /// what the online-GC skip compares a later state with, so a change after
    /// the capture is never hidden.
    pub fn gc_capture(&self) -> GcCapture {
        let r = self.refs.lock();
        GcCapture { registry: r.registry.clone(), head: r.head, epoch: r.epoch }
    }

    /// The GC roots of a capture: every entry of `floor` (the first capture
    /// of a GC run), every entry of the capture not in the floor, and the
    /// head of the capture. Reads the commit objects with no lock held.
    pub fn gc_roots_from(&self, floor: &Registry, c: &GcCapture) -> Result<crate::gc::GcRoots, MetaError> {
        let mut io = self.reader();
        let mounted = c.head.as_ref().map(|(commit, tree)| (commit, tree));
        c.registry
            .gc_roots_with_floor(floor, mounted, &mut io)
            .map_err(|e| MetaError::Corrupted(format!("GC roots: {e}")))
    }

    /// Commit and return the head commit key (CMT-02): when the tree did not
    /// change since the head commit, no commit object is written, the head
    /// stays and its key is returned. "Changed" is decided by the tree key,
    /// not the commit key. An error if the commit left no head.
    pub fn commit_head(&self) -> Result<ObjectKey, MetaError> {
        self.commit()?;
        self.head_commit().ok_or_else(|| MetaError::Corrupted("commit: no head commit after a commit".into()))
    }

    /// Make this store the state of the ref `init.owner` with head
    /// `init.head`. A mount calls it after `load_from_root`, before the
    /// write log is set.
    pub fn attach_refs(&self, init: RefsInit) {
        let mut r = self.refs.lock();
        r.owner = init.owner;
        r.node_id = init.node_id;
        r.head = init.head;
        r.registry = init.registry;
        r.needs_attach = false;
    }

    /// Run `f` in a raw-hash `put_ref` after the closure verify and before
    /// `commit_lock` is taken for the publish, and in `put_ref_fresh` before
    /// `commit_lock`; `None` removes it. A GC run
    /// inside it takes `commit_lock` through a commit, which is not
    /// re-entrant, so the hook must run with no lock held. It runs once per
    /// verify (so twice when the recheck sees a GC that began).
    #[doc(hidden)]
    pub fn test_set_ref_verify_hook(&self, f: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self.ref_verify_hook.lock() = f;
    }

    /// Set the clock of the commit time to `unix_secs` (0: the system
    /// clock again). For tests.
    #[doc(hidden)]
    pub fn test_set_clock(&self, unix_secs: u64) {
        self.clock_override.store(unix_secs, Ordering::Relaxed);
    }

    /// Unix seconds now, or the test clock.
    fn now_secs(&self) -> u64 {
        match self.clock_override.load(Ordering::Relaxed) {
            0 => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            t => t,
        }
    }
}

impl DictMetadataStore {
    /// Store the manifest node of `blocks` and return its digest, with no
    /// lock held (hash and put; the Phase B of a rebase step, D-02). A put
    /// error is kept for the next commit, as for every node write.
    pub fn prepare_manifest(&self, blocks: &[ObjectKey]) -> Result<ObjectKey, MetaError> {
        let mut w = self.writer();
        let digest = intern_manifest(&mut w, blocks);
        self.kept(w);
        Ok(digest)
    }

    /// [`Self::prepare_manifest`] with the keys as they are: one level 0 page
    /// put as a plain object, so the engine does not check the keys (see
    /// `testkit::raw_manifest`). A test seam.
    #[doc(hidden)]
    pub fn test_prepare_raw_manifest(&self, keys: &[ObjectKey]) -> ObjectKey {
        let mut w = self.writer();
        let digest = crate::store_io::NodeWrite::put_with(&mut w, &mut |cs| crate::testkit::raw_manifest(cs, keys));
        self.kept(w);
        digest
    }

    /// The manifest digest of `ino`, if it has one: the overlay, else a
    /// read of the manifest tree (often a cached node). Callers may hold
    /// namespace stripes across it. A read error is logged and gives
    /// `None` (a release that is lost so only leaks a refcount; GC is
    /// mark-based).
    pub fn manifest_digest(&self, ino: InodeId) -> Option<ObjectKey> {
        match self.manifest.read(&self.trees, &ino) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!("manifest of inode {ino}: {e}");
                None
            }
        }
    }

    /// The manifest digest of `ino`, if it has one: the overlay, else a
    /// read of the manifest tree. As [`Self::manifest_digest`], but a read
    /// error is returned, not logged (scrub reports it).
    pub fn manifest_of(&self, ino: InodeId) -> Result<Option<ObjectKey>, MetaError> {
        self.manifest.read(&self.trees, &ino)
    }

    /// Call `f` with each content key of the manifest node `digest`, in
    /// order. The node is read in windows of whole entries, never as a
    /// list, so RAM does not grow with the entry count.
    pub fn for_each_manifest_entry(
        &self,
        digest: &ObjectKey,
        f: &mut dyn FnMut(ObjectKey) -> Result<(), MetaError>,
    ) -> Result<(), MetaError> {
        crate::manifest_pages::for_each_page_key(&self.cs, digest, f)
    }

    /// The entries of the manifest node `digest` (a node read, no lock of
    /// this store held across it).
    pub fn manifest_entries(&self, digest: &ObjectKey) -> Result<Vec<ObjectKey>, MetaError> {
        load_manifest(&mut self.reader(), digest)
    }

    /// Make `digest` (from `prepare_manifest`) the manifest of `ino`: in the
    /// overlay of the manifest tree (a flush may follow, see `flush_trees`).
    pub fn set_manifest_digest(&self, ino: InodeId, digest: ObjectKey) -> Result<(), MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.manifest.write(ino, Some(digest));
        self.flush_trees();
        Ok(())
    }

    /// The entry of the xattr `name` of `ino`: the overlay, then the tree
    /// (one path of nodes). A name that `xattr::check_name` refuses is an
    /// error (it can have no entry, and its key could exceed `MAX_KEY`).
    fn xattr_entry(&self, ino: InodeId, name: &str) -> Result<XattrValue, MetaError> {
        crate::xattr::check_name(name)?;
        self.xattrs.read(&self.trees, &XattrKey::new(ino, name))?.ok_or(MetaError::NotFound(ino))
    }

    /// The length of the xattr `name` of `ino` (a size query), from its
    /// entry (inline) or the manifest root of its value (spilled): no value
    /// byte is read. Memory: one path of tree nodes and one manifest node.
    /// An absent name is `MetaError::NotFound(ino)`.
    pub fn xattr_len(&self, ino: InodeId, name: &str) -> Result<u64, MetaError> {
        let v = self.xattr_entry(ino, name)?;
        crate::xattr::value_len(&self.cs, &v)
    }

    /// Up to `size` bytes of the xattr `name` of `ino` from `offset` (fewer
    /// at the end, none past it). A spilled value reads only the manifest
    /// nodes and chunks of the range. Memory: the bytes asked for, one path
    /// of tree nodes and the reader of the range. An absent name is
    /// `MetaError::NotFound(ino)`.
    pub fn read_xattr(&self, ino: InodeId, name: &str, offset: u64, size: usize) -> Result<Vec<u8>, MetaError> {
        let v = self.xattr_entry(ino, name)?;
        crate::xattr::read_range(&self.cs, &v, offset, size)
    }

    /// Call `f` with each xattr name of `ino` in name byte order, streamed
    /// from a range scan of `ino BE .. (ino + 1) BE` merged with the pending
    /// edits (`MapTree::scan_keys`); `Break` stops it. Memory: the pending
    /// keys of the inode and one path of tree nodes, never a list of names.
    pub fn for_each_xattr_name(&self, ino: InodeId, f: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<(), MetaError> {
        let (start, end) = xattr_range(ino);
        let mut bad = None;
        self.xattrs.scan_keys(&self.trees, crate::pmap::shard_of(ino), &start, end.as_deref(), &mut |k| {
            match crate::xattr::name_of(k) {
                Ok(n) => f(n),
                Err(e) => {
                    bad = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        bad.map_or(Ok(()), Err)
    }

    /// Call `f` with the name and the value key of each spilled xattr of
    /// `ino` (inline values are skipped), in name byte order: the scan of
    /// [`Self::for_each_xattr_name`], and a read of each entry in the scan
    /// callback. `Break` stops it. Memory: one path of tree nodes and one
    /// entry, never a list of names. Scrub checks the values with it.
    pub fn for_each_spilled_xattr(
        &self,
        ino: InodeId,
        f: &mut dyn FnMut(&str, ObjectKey) -> ControlFlow<()>,
    ) -> Result<(), MetaError> {
        let (start, end) = xattr_range(ino);
        let mut bad = None;
        self.xattrs.scan_keys(&self.trees, crate::pmap::shard_of(ino), &start, end.as_deref(), &mut |k| {
            let got = crate::xattr::name_of(k)
                .and_then(|name| Ok((name, self.xattrs.read(&self.trees, &XattrKey::from_encoded(k)?)?)));
            match got {
                Ok((name, Some(XattrValue::Spilled(key)))) => f(name, key),
                Ok(_) => ControlFlow::Continue(()),
                Err(e) => {
                    bad = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        bad.map_or(Ok(()), Err)
    }

    /// Delete every xattr of `ino`, pending and in the tree: scans of at
    /// most `tree_flush` keys from a resume key, a delete for each, a flush
    /// between them; no lock is held across a scan.
    fn delete_xattrs(&self, ino: InodeId) -> Result<(), MetaError> {
        let (mut from, end) = xattr_range(ino);
        let batch = self.tree_flush.load(Ordering::Relaxed).max(1);
        loop {
            let mut keys: Vec<Vec<u8>> = Vec::new();
            self.xattrs.scan_keys(&self.trees, crate::pmap::shard_of(ino), &from, end.as_deref(), &mut |k| {
                keys.push(k.to_vec());
                if keys.len() >= batch { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            })?;
            let Some(last) = keys.last() else { return Ok(()) };
            // The next scan starts just after the last key.
            from = last.clone();
            from.push(0);
            for k in &keys {
                self.xattrs.write(XattrKey::from_encoded(k)?, None);
            }
            self.flush_trees();
        }
    }
}

impl MetadataStore for DictMetadataStore {
    fn create_inode(&self, meta: &InodeMeta) -> Result<InodeId, MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        // The inode is written at the next flush; until then only the cache has it.
        self.insert_inode(None, meta)
    }

    fn create_inode_at(&self, ino: InodeId, meta: &InodeMeta) -> Result<InodeId, MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.insert_inode(Some(ino), meta)
    }

    fn get_inode(&self, ino: InodeId) -> Result<InodeMeta, MetaError> {
        self.load_meta(ino)
    }

    fn update_inode(&self, meta: &InodeMeta) -> Result<(), MetaError> {
        // The whole value is replaced (see `modify_inode` for a change of a
        // few fields that must not lose a concurrent one).
        self.modify_inode(meta.ino, |m| *m = meta.clone())
    }

    fn delete_inode(&self, ino: InodeId) -> Result<(), MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        // A pending delete, written with the size it had in the same hold of
        // the overlay shard lock (read-modify-write): of two deletes, one
        // counts and the other gets `NotFound`.
        let (size, mode) = self.inodes.read_modify_write(&self.trees, &ino, |cur| match checked_inode(ino, cur) {
            Err(e) => (None, Err(e)),
            Ok(None) => (None, Err(MetaError::NotFound(ino))),
            Ok(Some(m)) => (Some(None), Ok((m.size, m.mode))),
        })??;
        // The counts follow the delete at once: the scans below can fail,
        // and a retry gets `NotFound`.
        self.add_size(size, 0);
        self.inode_count.try_update(Ordering::Relaxed, Ordering::Relaxed, |c| {
            Some(c.saturating_sub(1))
        }).ok();
        // Drop every per-inode map entry: a leftover manifest/xattr/dir entry
        // would keep the deleted content reachable (never garbage-collected).
        // Both scans run, also when the first fails; an error leaves only
        // leftover entries of a deleted inode.
        self.manifest.write(ino, None);
        let xattrs = self.delete_xattrs(ino);
        // The entries of a directory (`.` and `..` of an empty one); a file
        // has none, so its range is not scanned.
        let entries = if mode & S_IFMT == S_IFDIR { self.delete_dir_entries(ino) } else { Ok(()) };
        self.flush_trees();
        xattrs.and(entries)
    }

    fn create_directory(
        &self,
        parent_ino: InodeId,
        name: &str,
        meta: &InodeMeta,
    ) -> Result<InodeId, MetaError> {
        self.make_directory(parent_ino, name, None, meta)
    }

    fn create_directory_at(
        &self,
        parent_ino: InodeId,
        name: &str,
        ino: InodeId,
        meta: &InodeMeta,
    ) -> Result<InodeId, MetaError> {
        self.make_directory(parent_ino, name, Some(ino), meta)
    }

    /// Every entry in name byte order (a list: the file system streams its
    /// readdir replies from `for_each_dir_entry`).
    fn list_directory(&self, ino: InodeId) -> Result<Vec<DirEntry>, MetaError> {
        let mut out = Vec::new();
        self.for_each_dir_entry(ino, &mut |name, child, _| {
            out.push(DirEntry { name: name.to_string(), ino: child });
            ControlFlow::Continue(())
        })?;
        Ok(out)
    }

    /// One read of the entry; on a miss, one read of the parent's `.` tells
    /// `NotADirectory` from `NotFound(0)`.
    fn lookup(&self, parent_ino: InodeId, name: &str) -> Result<InodeId, MetaError> {
        if name.len() > NAME_MAX {
            return Err(MetaError::NameTooLong(name.len()));
        }
        if name.is_empty() {
            return Err(self.missing_entry(parent_ino));
        }
        match self.dirs.read(&self.trees, &entry_key(parent_ino, name))? {
            Some(v) => Ok(v.ino),
            None => Err(self.missing_entry(parent_ino)),
        }
    }

    /// A new name for `ino` in `parent_ino` (`AlreadyExists` if taken; `.`
    /// and `..` are refused). The type byte comes from the mode of `ino`,
    /// read before the insert (0 if it has no inode).
    fn link(&self, parent_ino: InodeId, name: &str, ino: InodeId) -> Result<(), MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        check_name(name)?;
        if name == "." || name == ".." {
            return Err(MetaError::InvalidName(name.to_string()));
        }
        self.check_dir(parent_ino)?;
        let kind = checked_inode(ino, self.inodes.read(&self.trees, &ino)?)?.map_or(0, |m| kind_of(m.mode));
        self.add_entry(parent_ino, name, DirValue { ino, kind })
    }

    /// Remove the name (`NotFound(0)` if absent; `.` and `..` are refused).
    fn unlink(&self, parent_ino: InodeId, name: &str) -> Result<(), MetaError> {
        self.changes.fetch_add(1, Ordering::Relaxed);
        if name == "." || name == ".." {
            return Err(MetaError::InvalidName(name.to_string()));
        }
        if name.is_empty() || name.len() > NAME_MAX {
            return Err(self.missing_entry(parent_ino));
        }
        let found = self.dirs.read_modify_write(&self.trees, &entry_key(parent_ino, name), |cur| match cur {
            None => (None, false),
            Some(_) => (Some(None), true),
        })?;
        if !found {
            return Err(self.missing_entry(parent_ino));
        }
        self.flush_trees();
        Ok(())
    }

    fn set_manifest(&self, ino: InodeId, blocks: &[ObjectKey]) -> Result<(), MetaError> {
        let digest = self.prepare_manifest(blocks)?;
        self.set_manifest_digest(ino, digest)
    }

    fn get_manifest(&self, ino: InodeId) -> Result<Vec<ObjectKey>, MetaError> {
        let digest = self.manifest.read(&self.trees, &ino)?.ok_or(MetaError::NotFound(ino))?;
        load_manifest(&mut self.reader(), &digest)
    }

    /// A blind put of one entry (no read-modify-write; the file system
    /// orders the calls of one inode with its stripe). A value that does not
    /// fit the leaf entry is spilled first, with no lock held: the commit
    /// syncs the chunk store before the root that refers to it is logged.
    fn set_xattr(&self, ino: InodeId, name: &str, value: &[u8]) -> Result<(), MetaError> {
        crate::xattr::check_name(name)?;
        let v = if fits_inline(name.len(), value.len()) {
            XattrValue::Inline(value.to_vec())
        } else {
            XattrValue::Spilled(crate::xattr::spill(&self.cs, value)?)
        };
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.xattrs.write(XattrKey::new(ino, name), Some(v));
        self.flush_trees();
        Ok(())
    }

    /// The whole value (the trait returns it). One entry read, then the
    /// value of that same entry; the file system uses the bounded calls
    /// (`xattr_len`, `read_xattr`, plan 26-16).
    fn get_xattr(&self, ino: InodeId, name: &str) -> Result<Vec<u8>, MetaError> {
        let v = self.xattr_entry(ino, name)?;
        crate::xattr::read_range(&self.cs, &v, 0, usize::MAX)
    }

    /// The names of `ino` in name byte order (a list: the file system uses
    /// `for_each_xattr_name`).
    fn list_xattrs(&self, ino: InodeId) -> Result<Vec<String>, MetaError> {
        let mut out = Vec::new();
        self.for_each_xattr_name(ino, &mut |n| {
            out.push(n.to_string());
            ControlFlow::Continue(())
        })?;
        Ok(out)
    }

    fn remove_xattr(&self, ino: InodeId, name: &str) -> Result<(), MetaError> {
        self.xattr_entry(ino, name)?;
        self.changes.fetch_add(1, Ordering::Relaxed);
        self.xattrs.write(XattrKey::new(ino, name), None);
        self.flush_trees();
        Ok(())
    }

    fn root_ino(&self) -> InodeId {
        1
    }

    fn commit(&self) -> Result<ObjectKey, MetaError> {
        // Changes made after the cut are left for the next commit.
        let p = self.begin_commit()?;
        self.finish_commit(p)
    }
}

/// The metadata values that the root record `root` refers to, each a file
/// value: the spilled xattr values (metadata, with no refcount). The root
/// record, the nodes of the map trees and the pages of the manifest lists are
/// single objects and are not here (see [`tree_nodes`]); nor are file content
/// keys (see [`content_keys`]).
pub fn referenced_roots(
    io: &mut impl crate::store_io::NodeRead,
    root: &ObjectKey,
) -> Result<Vec<ObjectKey>, MetaError> {
    referenced(io, root).map(|(meta, _)| meta)
}

/// The file content keys (in the chunk store) that the root record `root`
/// refers to: the entries of the manifests.
pub fn content_keys(io: &mut impl crate::store_io::NodeRead, root: &ObjectKey) -> Result<Vec<ObjectKey>, MetaError> {
    referenced(io, root).map(|(_, content)| content)
}

pub(crate) fn referenced(
    io: &mut impl crate::store_io::NodeRead,
    root: &ObjectKey,
) -> Result<(Vec<ObjectKey>, Vec<ObjectKey>), MetaError> {
    let (mut nodes, mut content) = (Vec::new(), Vec::new());
    for_each_referenced(io, root, &mut |r, k| {
        match r {
            Ref::Node => nodes.push(k),
            Ref::Content => content.push(k),
            // Not a file value: see `tree_nodes`.
            Ref::Tree | Ref::Object => {}
        }
        Ok(())
    })?;
    Ok((nodes, content))
}

/// What a key of [`for_each_referenced`] is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Ref {
    /// A metadata value (a file value, see [`referenced_roots`]).
    Node,
    /// A file content key (see [`content_keys`]).
    Content,
    /// A node of a map tree (see [`tree_nodes`]): one engine object, not a
    /// file value. The walk reads it, so the read checks it.
    Tree,
    /// The root record or a page of a manifest list (see [`tree_nodes`]): one
    /// engine object, not a file value. It is given before the walk reads it,
    /// so that a scrub finds it when it is missing or damaged.
    Object,
}

/// The IDs of the objects of the root record `root` that are not file values,
/// as keys: the root record itself, each node of the map trees (once per
/// parent that refers to it), and each page of each manifest list.
/// [`referenced_roots`] has only file values; these are single objects (never
/// open one as a file).
///
/// For tests only (unit and integration tests of the workspace): the list
/// has every node of every tree, O(nodes) in RAM. Product code walks the
/// trees with a callback (`for_each_referenced`).
#[doc(hidden)]
pub fn tree_nodes(io: &mut impl crate::store_io::NodeRead, root: &ObjectKey) -> Result<Vec<ObjectKey>, MetaError> {
    let cs = io.chunk_store();
    let bytes = read_root(cs, root)?;
    let at = |o: usize| parse_key(&bytes[o..o + KEY_BYTES]);
    // The root record, then the objects of the trees in the order of
    // `for_each_referenced`: the manifest tree (its nodes and its manifest
    // pages), the refcounts, the xattrs, the inodes, then the directories.
    let mut out = vec![*root];
    for (name, o) in [
        ("manifest_data", root_rec::MANIFEST_DATA),
        ("refcounts", root_rec::REFCOUNTS),
        ("xattr_data", root_rec::XATTR_DATA),
        ("inode_data", root_rec::INODE_DATA),
        ("dir_data", root_rec::DIR_DATA),
    ] {
        let out = std::cell::RefCell::new(&mut out);
        walk_tree(cs, name, &at(o), &mut |id| {
            out.borrow_mut().push(id);
            Ok(())
        }, &mut |k, v| {
            if name == "manifest_data" {
                let list = manifest_leaf(k, v)?;
                crate::manifest_pages::walk_pages(cs, &list, &mut |p| { out.borrow_mut().push(*p); Ok(()) }, &mut |_| Ok(()))?;
            }
            Ok(())
        })?;
    }
    Ok(out)
}

/// A callback of [`walk_tree`] for each leaf entry (key, value).
type LeafFn<'a> = dyn FnMut(&[u8], &[u8]) -> Result<(), MetaError> + 'a;

/// Walk the tree `root` (map `name`) with one path of nodes and no cache
/// (the GC mark must not fill the node cache): `node` gets each node ID,
/// parent first; `leaf` each entry of each leaf. An error of a callback
/// stops the walk and is returned.
///
/// Every node is visited (scrub and the test helpers never skip).
fn walk_tree(
    cs: &ChunkStore,
    name: &str,
    root: &ObjectKey,
    node: &mut dyn FnMut(ObjectKey) -> Result<(), MetaError>,
    leaf: &mut LeafFn<'_>,
) -> Result<(), MetaError> {
    let mut failed = None;
    let ctx = prolly::Ctx::uncached(cs);
    let done = prolly::visit(&ctx, &crate::store_io::to_id(root), &mut |v| {
        let r = node(crate::store_io::to_key(v.id)).and_then(|()| v.entries.iter().try_for_each(|(k, val)| leaf(k, val)));
        match r {
            Ok(()) => true,
            Err(e) => {
                failed = Some(e);
                false
            }
        }
    })
    .map_err(|e| crate::pmap::tree_err(name, e))?;
    match failed {
        Some(e) => Err(e),
        None if done => Ok(()),
        None => Err(MetaError::Corrupted(format!("{name} tree: walk stopped"))),
    }
}

/// The manifest key of a leaf entry of the manifest tree (an 8-byte ino
/// and a 33-byte key, else corrupt).
fn manifest_leaf(k: &[u8], v: &[u8]) -> Result<ObjectKey, MetaError> {
    if k.len() != 8 || v.len() != KEY_BYTES {
        return Err(MetaError::Corrupted(format!(
            "manifest_data tree: entry of a {}-byte key and a {}-byte value", k.len(), v.len()
        )));
    }
    Ok(parse_key(v))
}

/// Check a leaf entry of the refcount tree (a 33-byte key and an 8-byte
/// count, else corrupt).
fn refcount_leaf(k: &[u8], v: &[u8]) -> Result<(), MetaError> {
    if k.len() != KEY_BYTES || v.len() != 8 {
        return Err(MetaError::Corrupted(format!(
            "refcounts tree: entry of a {}-byte key and a {}-byte value", k.len(), v.len()
        )));
    }
    Ok(())
}

/// Check a leaf entry of the inode tree (an 8-byte ino and an inline
/// record of 56 or 72 bytes, else corrupt).
fn inode_leaf(k: &[u8], v: &[u8]) -> Result<(), MetaError> {
    if k.len() != 8 || (v.len() != 56 && v.len() != 72) {
        return Err(MetaError::Corrupted(format!(
            "inode_data tree: entry of a {}-byte key and a {}-byte value", k.len(), v.len()
        )));
    }
    Ok(())
}

/// Check a leaf entry of the directory tree (a key of at least 9 bytes and
/// a 9-byte value, else corrupt).
fn dir_leaf(k: &[u8], v: &[u8]) -> Result<(), MetaError> {
    if k.len() < 9 || v.len() != 9 {
        return Err(MetaError::Corrupted(format!(
            "dir_data tree: entry of a {}-byte key and a {}-byte value", k.len(), v.len()
        )));
    }
    Ok(())
}

/// The spilled value key of a leaf entry of the xattr tree, if any (a key
/// of at least 9 bytes and a value that `XattrValue::decode` takes, else
/// corrupt).
fn xattr_leaf(k: &[u8], v: &[u8]) -> Result<Option<ObjectKey>, MetaError> {
    use crate::pmap::TreeValue;
    if k.len() < 9 {
        return Err(MetaError::Corrupted(format!("xattr_data tree: entry of a {}-byte key", k.len())));
    }
    match XattrValue::decode(v).map_err(|m| MetaError::Corrupted(format!("xattr_data tree: {m}")))? {
        XattrValue::Spilled(key) => Ok(Some(key)),
        XattrValue::Inline(_) => Ok(None),
    }
}

/// Call `f` with each key that the root record `root` refers to, without a
/// list of them (the GC mark, #207). A key can come more than once. The
/// manifest lists are read one page for each level and the trees with one
/// path of nodes: RAM does not grow with the entry count. The tree nodes are
/// `Ref::Tree`; the root record and the manifest pages are `Ref::Object`; a
/// spilled xattr value is `Ref::Node` (its manifest nodes and chunks).
///
/// Strict: the first error ends the walk and is returned (the GC must
/// not go on after a missing object). This is
/// [`for_each_referenced_lenient`] with a `bad` that returns the error. It
/// visits every node of every tree.
pub(crate) fn for_each_referenced(
    io: &mut impl crate::store_io::NodeRead,
    root: &ObjectKey,
    f: &mut dyn FnMut(Ref, ObjectKey) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    for_each_referenced_with(io, root, f, &mut Err)
}

/// [`for_each_referenced`] for scrub: the walk goes on after bad data.
///
/// - An error of one manifest (the listing of one leaf entry of the
///   manifest tree) goes to `bad`, then the walk goes on with the next
///   entry. The manifest key was given to `f` before, as `Ref::Node`.
/// - An error of the walk of one map tree goes to `bad`, then the walk
///   goes on with the next map.
/// - An error of the root record read is returned: nothing else can be
///   read.
///
/// An `Err` of `bad` ends the walk and is returned. An error of `f` also
/// goes to `bad` (the caller keeps it apart and makes `bad` return it).
pub(crate) fn for_each_referenced_lenient(
    io: &mut impl crate::store_io::NodeRead,
    root: &ObjectKey,
    f: &mut dyn FnMut(Ref, ObjectKey) -> Result<(), MetaError>,
    bad: &mut dyn FnMut(MetaError) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    for_each_referenced_with(io, root, f, bad)
}

/// The walk of [`for_each_referenced`] and [`for_each_referenced_lenient`].
fn for_each_referenced_with(
    io: &mut impl crate::store_io::NodeRead,
    root: &ObjectKey,
    f: &mut dyn FnMut(Ref, ObjectKey) -> Result<(), MetaError>,
    bad: &mut dyn FnMut(MetaError) -> Result<(), MetaError>,
) -> Result<(), MetaError> {
    let cs = io.chunk_store();
    let bytes = read_root(cs, root)?;
    let at = |o: usize| parse_key(&bytes[o..o + KEY_BYTES]);
    let manifests = at(root_rec::MANIFEST_DATA);
    f(Ref::Object, *root)?;
    // The manifest tree: its nodes, and per leaf entry the pages of the
    // manifest list and its content keys. `f` and `bad` are used by both callbacks, one at a
    // time.
    let f = std::cell::RefCell::new(f);
    let bad = std::cell::RefCell::new(bad);
    let map = |r: Result<(), MetaError>| r.or_else(|e| (bad.borrow_mut())(e));
    map(walk_tree(cs, "manifest_data", &manifests, &mut |id| (f.borrow_mut())(Ref::Tree, id), &mut |k, v| {
        let manifest = manifest_leaf(k, v)?;
        // An error of a page goes to `bad`: the walk goes on.
        crate::manifest_pages::walk_pages(
            cs,
            &manifest,
            &mut |p| (f.borrow_mut())(Ref::Object, *p),
            &mut |k| (f.borrow_mut())(Ref::Content, k),
        )
        .or_else(|e| (bad.borrow_mut())(e))
    }))?;
    // The refcount tree: its nodes only (a counted content key is not a
    // reference; the manifests give the live content).
    map(walk_tree(cs, "refcounts", &at(root_rec::REFCOUNTS), &mut |id| (f.borrow_mut())(Ref::Tree, id), &mut refcount_leaf))?;
    // The xattr tree: its nodes, and each spilled value.
    map(walk_tree(cs, "xattr_data", &at(root_rec::XATTR_DATA), &mut |id| (f.borrow_mut())(Ref::Tree, id), &mut |k, v| {
        match xattr_leaf(k, v)? {
            Some(key) => (f.borrow_mut())(Ref::Node, key),
            None => Ok(()),
        }
    }))?;
    // The inode tree: its nodes only (the records are inline and hold no key).
    map(walk_tree(cs, "inode_data", &at(root_rec::INODE_DATA), &mut |id| (f.borrow_mut())(Ref::Tree, id), &mut inode_leaf))?;
    // The directory tree: its nodes only (an entry holds an ino, no key).
    map(walk_tree(cs, "dir_data", &at(root_rec::DIR_DATA), &mut |id| (f.borrow_mut())(Ref::Tree, id), &mut dir_leaf))
}

/// The bytes of the root record `root`: one object. Its size is checked.
fn read_root(cs: &ChunkStore, root: &ObjectKey) -> Result<Vec<u8>, MetaError> {
    let bytes = crate::store_io::get_object(cs, root).map_err(|e| crate::store_io::node_err("root node", root, e))?;
    check_root_len(bytes.len())?;
    Ok(bytes)
}

/// The start of the error that [`DictMetadataStore::load_from_root`] gives
/// for a root record whose fields are not prolly tree roots. An interim
/// build of store format 8 wrote flat maps there; no read path exists for
/// them, and a mount refuses such a store (message M19).
pub const FLAT_MAPS_REFUSED: &str = "root record: the metadata maps are not prolly trees";

/// Error (starting with [`FLAT_MAPS_REFUSED`]) unless the root object of
/// each of the five map fields of the root record `bytes` is a prolly node:
/// one verified read of one object per field, nothing else.
fn check_tree_fields(cs: &ChunkStore, bytes: &[u8]) -> Result<(), MetaError> {
    let fields = [
        ("inode_data", root_rec::INODE_DATA),
        ("dir_data", root_rec::DIR_DATA),
        ("manifest_data", root_rec::MANIFEST_DATA),
        ("xattr_data", root_rec::XATTR_DATA),
        ("refcounts", root_rec::REFCOUNTS),
    ];
    for (name, off) in fields {
        let key = parse_key(&bytes[off..off + KEY_BYTES]);
        let node = cs.read(&crate::store_io::to_id(&key))
            .map_err(|e| crate::store_io::node_err(name, &key, e))?;
        if !node.starts_with(&prolly::NODE_MAGIC) {
            let head = &node[..node.len().min(prolly::NODE_MAGIC.len())];
            let hex: String = head.iter().map(|b| format!("{b:02x}")).collect();
            return Err(MetaError::Corrupted(format!(
                "{FLAT_MAPS_REFUSED}: field {name} starts with {hex:?}"
            )));
        }
    }
    Ok(())
}

/// Error unless `len` is the size of a root record.
fn check_root_len(len: usize) -> Result<(), MetaError> {
    if len != root_rec::SIZE {
        return Err(MetaError::Corrupted(format!(
            "root record: expected {} bytes, got {}",
            root_rec::SIZE, len
        )));
    }
    Ok(())
}

/// Append the `KEY_BYTES` bytes of `d`.
fn put_digest(buf: &mut Vec<u8>, d: &ObjectKey) {
    buf.extend_from_slice(&d.0);
}

impl DictMetadataStore {
    /// Reconstruct a `DictMetadataStore` from the node store and a root key
    /// previously returned by `commit()`.
    ///
    /// Restores the working roots of the inode, directory, manifest,
    /// refcount and xattr trees and the inode numbering state so that
    /// subsequent operations continue seamlessly.
    /// The counts come from the root record; the root inode is checked with
    /// one tree read (no walk).
    ///
    /// Each of the five map fields must be the root of a prolly tree (one
    /// read per field): else the error is `MetaError::Corrupted` that starts
    /// with [`FLAT_MAPS_REFUSED`] (an interim build of store format 8 wrote
    /// flat maps there; they are refused, never read).
    pub fn load_from_root(io: Arc<Mutex<StoreIo>>, root: &ObjectKey) -> Result<Self, MetaError> {
        let mut io_guard = lock_stats::lock(&io, Site::Io);

        // Read root record bytes
        let bytes = (*io_guard).get_object(root)
            .map_err(|e| crate::store_io::node_err("root node", root, e))?;

        check_root_len(bytes.len())?;
        let digest_at = |o: usize| parse_key(&bytes[o..o + KEY_BYTES]);
        let u64_at = |o: usize| u64::from_le_bytes(bytes[o..o + 8].try_into().unwrap());

        let root_dir_ino = u64_at(root_rec::ROOT_DIR_INO);
        let next_ino = u64_at(root_rec::NEXT_INO);
        let inode_data_digest = digest_at(root_rec::INODE_DATA);
        let dir_data_digest = digest_at(root_rec::DIR_DATA);
        let manifest_data_digest = digest_at(root_rec::MANIFEST_DATA);
        let xattr_data_digest = digest_at(root_rec::XATTR_DATA);
        let refcount_data_digest = digest_at(root_rec::REFCOUNTS);
        let initial_logical_bytes = u64_at(root_rec::LOGICAL_BYTES);
        let initial_inode_count = u64_at(root_rec::INODE_COUNT);

        // Restore next_ino exactly.
        let mut inode_alloc = InodeAlloc::new();
        inode_alloc.set_next_ino(next_ino);

        let cs = Arc::clone(io_guard.store());
        let trees = TreeIo::new(Arc::clone(&cs), io_guard.node_cache(), io_guard.tree_config());
        drop(io_guard);

        // Each field must be a tree root before any tree is read.
        check_tree_fields(&cs, &bytes)?;

        // The working root; only the root inode is read (sanity check).
        let inodes = MapTree::with_sites("inode_data", Site::InodeLive, Site::InodeData, crate::store_io::to_id(&inode_data_digest));
        if inodes.read(&trees, &root_dir_ino)?.is_none() {
            return Err(MetaError::Corrupted(format!(
                "root dir ino {} not found in inode_data after reload",
                root_dir_ino
            )));
        }

        // The working root; no entry is read here.
        let dirs = MapTree::with_sites("dir_data", Site::DirLive, Site::DirData, crate::store_io::to_id(&dir_data_digest));

        Ok(DictMetadataStore {
            io,
            cs,
            unsynced_puts: AtomicU64::new(0),
            tree_flush: AtomicUsize::new(TREE_FLUSH),
            put_error: lk(None),
            refcount_error: lk(None),
            inode_alloc: lk(inode_alloc).timed(Site::InodeAlloc),
            inodes,
            dirs,
            changes: AtomicU64::new(0),
            committed_changes: AtomicU64::new(0),
            // The working root; no manifest is read here.
            manifest: MapTree::new("manifest_data", Site::ManifestData, crate::store_io::to_id(&manifest_data_digest)),
            trees,
            apply_lock: sync::Mutex::new(Rank::Apply, ()),
            prepared: AtomicBool::new(false),
            // The working root; no xattr is read here.
            xattrs: MapTree::new("xattr_data", Site::XattrData, crate::store_io::to_id(&xattr_data_digest)),
            pre_root_sync: lk(None),
            refcounts: MapTree::new("refcounts", Site::Refcounts, crate::store_io::to_id(&refcount_data_digest)),
            logical_bytes: AtomicU64::new(initial_logical_bytes),
            inode_count: AtomicU64::new(initial_inode_count),
            wal: lk(None).timed(Site::Wal),
            wal_fail_seq: AtomicU64::new(0),
            wal_fail_cleared: AtomicU64::new(0),
            commit_lock: sync::Mutex::new(Rank::Rename, ()),
            commit_fault: std::sync::atomic::AtomicU8::new(0),
            last_root: lk(Some(*root)),
            last_stats: lk(CommitStats::default()),
            refs: lk(RefState { needs_attach: true, ..RefState::detached() }),
            clock_override: AtomicU64::new(0),
            ref_verify_hook: lk(None),
        })
    }
}

/// The inode record `m` read under key `ino`: a record that carries
/// another inode number is corrupt (a caller that writes it back would
/// change that other inode).
fn checked_inode(ino: InodeId, m: Option<InodeMeta>) -> Result<Option<InodeMeta>, MetaError> {
    match m {
        Some(m) if m.ino != ino => Err(MetaError::Corrupted(format!(
            "inode_data tree: record of ino {} under key {ino}", m.ino
        ))),
        m => Ok(m),
    }
}

/// Parse an `ObjectKey` from a `KEY_BYTES`-byte slice.
fn parse_key(bytes: &[u8]) -> ObjectKey {
    ObjectKey(bytes.try_into().expect("a KEY_BYTES slice"))
}


// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn new_store_root_dir_has_current_times() {
        let dir = tempfile::TempDir::new().unwrap();
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let store = DictMetadataStore::new(Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap())));
        let root = store.get_inode(1).unwrap();
        assert!(root.mtime_sec >= before, "root mtime {} (epoch 0 shows as 1969)", root.mtime_sec);
        assert!(root.ctime_sec >= before, "root ctime {}", root.ctime_sec);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn dirs_and_inodes_survive_flushes_commit_and_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(tmp.path()).unwrap()));
        let store = DictMetadataStore::new(io.clone());
        let mut expect = Vec::new();
        for d in 0..10u64 {
            let dir = store
                .create_directory(1, &format!("d{d}"), &InodeMeta::new_directory(0, 0, 0, 0o040_755))
                .unwrap();
            for f in 0..10u64 {
                let ino = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
                store.link(dir, &format!("f{f}"), ino).unwrap();
                let mut m = store.get_inode(ino).unwrap();
                m.size = d * 100 + f;
                store.update_inode(&m).unwrap();
                expect.push((dir, format!("f{f}"), ino, m.size));
            }
            store.unlink(dir, "f0").unwrap();
        }
        // The overlays stayed bounded (dirty entries are written in
        // batches, so the final commit stays small), and every change is
        // still visible.
        assert!(store.inodes.dirty() < TREE_FLUSH);
        assert!(store.dirs.dirty() < TREE_FLUSH);
        let check = |s: &DictMetadataStore| {
            for (dir, name, ino, size) in &expect {
                if name == "f0" {
                    assert!(s.lookup(*dir, name).is_err());
                    continue;
                }
                assert_eq!(s.lookup(*dir, name).unwrap(), *ino);
                assert_eq!(s.get_inode(*ino).unwrap().size, *size);
            }
            assert_eq!(s.list_directory(1).unwrap().len(), 12); // . .. d0..d9
        };
        check(&store);
        let root = store.commit().unwrap();
        check(&store);
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();
        check(&reloaded);
        assert_eq!(reloaded.logical_bytes(), store.logical_bytes());
    }
    use super::*;
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};
    use tempfile::TempDir;

    fn new_dir_meta() -> InodeMeta {
        InodeMeta::new_directory(0, 1000, 1000, S_IFDIR | 0o755)
    }

    fn new_file_meta() -> InodeMeta {
        InodeMeta::new_file(0, 1000, 1000, 0o644)
    }

    /// A write log whose write-out fails once with `first` (then works).
    struct WriteOutOnce(std::sync::Mutex<Option<WalError>>);

    impl WalStrategy for WriteOutOnce {
        fn append(&self, _: &WalEntry) -> Result<Lsn, WalError> {
            Ok(Lsn(1))
        }
        fn write_out(&self, _: Lsn) -> Result<(), WalError> {
            self.0.lock().unwrap().take().map_or(Ok(()), Err)
        }
        fn flush_and_sync(&self) -> Result<(), WalError> {
            Ok(())
        }
        fn shutdown(&self) -> Result<(), WalError> {
            Ok(())
        }
    }

    // Issue #170: under a slow disk the write-out of a request waited 10 s
    // for another thread's record write, and that timeout was counted as a
    // log failure, so every later fsync failed with EIO until the next
    // commit, though nothing was lost. A real write-out error still fails
    // the later fsyncs.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_write_out_wait_timeout_does_not_fail_later_fsyncs() {
        let timeout = crate::wal::wait_for(&chunk_store::sync::SyncWait::default(), std::time::Instant::now()).unwrap_err();
        let (_d, mut store) = make_store();
        store.set_wal(Box::new(WriteOutOnce(std::sync::Mutex::new(Some(timeout)))));
        store.log_op(b"queued".to_vec());
        store.flush_wal().expect("a write-out that only waited too long must not fail the fsync");
        let (_d, mut store) = make_store();
        store.set_wal(Box::new(WriteOutOnce(std::sync::Mutex::new(Some(WalError::Io(std::io::Error::other("disk")))))));
        store.log_op(b"lost".to_vec());
        assert!(store.flush_wal().is_err(), "a failed write-out fails the fsync until the next commit");
    }

    /// Create a new DictMetadataStore backed by a temporary directory.
    /// Returns (TempDir, store) — TempDir must be kept alive while store is used.
    fn make_store() -> (TempDir, DictMetadataStore) {
        let dir = TempDir::new().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let store = DictMetadataStore::new(io);
        (dir, store)
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_delete_inode_drops_manifest_xattrs_and_dir_entries() {
        // Leftover per-inode map entries keep deleted content reachable for GC.
        let (_d, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        crate::testkit::set_raw_manifest(&store, ino, &[ObjectKey::example(9)]).unwrap();
        store.set_xattr(ino, "user.k", b"v").unwrap();
        store.delete_inode(ino).unwrap();
        assert!(store.get_manifest(ino).is_err());
        assert!(store.get_xattr(ino, "user.k").is_err());

        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        store.unlink(1, "d").unwrap();
        store.delete_inode(d).unwrap();
        assert!(store.list_directory(d).is_err());
    }

    // Review 26 A-WR-01: a tree read error in the scans of `delete_inode`
    // (after the inode is gone) is returned, and the inode and logical-byte
    // counts still follow the delete.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_failed_delete_scan_still_counts_the_delete() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (io, store) = mem_store(&mem);
        let mut m = new_file_meta();
        m.size = 4096;
        let f = store.create_inode(&m).unwrap();
        store.set_xattr(f, "user.a", b"x").unwrap();
        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        store.unlink(1, "d").unwrap();
        let root = store.commit().unwrap();
        // A new store from the root, with an empty node cache.
        let cs = Arc::clone(lock_stats::lock(&io, Site::Io).store());
        let io = Arc::new(Mutex::new(StoreIo::new("mem", cs)));
        let store = DictMetadataStore::load_from_root(io, &root).unwrap();
        let (count, bytes) = (store.inode_count(), store.logical_bytes());
        for ino in [f, d] {
            // The inode path is cached; the xattr and dir scans read the disk.
            store.get_inode(ino).unwrap();
            mem.fail_reads(true);
            let r = store.delete_inode(ino);
            mem.fail_reads(false);
            assert!(mem.fired(storage::mem_shared::Switch::FailReads) > 0, "the failed pack read was the cause");
            assert!(r.is_err(), "the scan of {ino} failed");
            assert!(matches!(store.get_inode(ino), Err(MetaError::NotFound(_))), "{ino} is gone");
        }
        assert_eq!(store.inode_count(), count - 2);
        assert_eq!(store.logical_bytes(), bytes - 4096);
    }

    // Review 26 A-IN-01: an inode record that carries another inode number
    // than its key is corrupt: an error, not a panic, and never written
    // back under the other number.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn an_inode_record_under_another_key_is_corrupt() {
        let (_d, store) = make_store();
        let f = store.create_inode(&new_file_meta()).unwrap();
        let mut m = store.get_inode(f).unwrap();
        m.ino = f + 100;
        // As a tree read gives it: the overlay answers first.
        store.inodes.write(f, Some(m));
        let corrupt = |r: Result<(), MetaError>| matches!(r, Err(MetaError::Corrupted(_)));
        assert!(corrupt(store.get_inode(f).map(drop)));
        assert!(corrupt(store.modify_inode(f, |m| m.nlinks += 1)));
        assert!(corrupt(store.link(1, "x", f)));
        assert!(corrupt(store.delete_inode(f)));
    }

    /// The stored form of the xattr `name` of `ino` (overlay, then tree).
    fn xattr_form(store: &DictMetadataStore, ino: u64, name: &str) -> Option<XattrValue> {
        store.xattrs.read(&store.trees, &XattrKey::new(ino, name)).unwrap()
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_value_that_fits_is_inline_and_a_larger_one_spills() {
        let (_d, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        let mut want = Vec::new();
        for n in [1usize, 255] {
            let fits = prolly::MAX_ENTRY - 13 - n;
            for (name, len) in [("a".repeat(n), fits), ("b".repeat(n), fits + 1)] {
                let v: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
                store.set_xattr(ino, &name, &v).unwrap();
                want.push((name, v));
            }
        }
        let check = |store: &DictMetadataStore| {
            for (name, v) in &want {
                let inline = name.starts_with('a');
                match xattr_form(store, ino, name).unwrap() {
                    XattrValue::Inline(b) => assert!(inline && b == *v, "{} bytes inline", v.len()),
                    XattrValue::Spilled(_) => assert!(!inline, "{} bytes spilled", v.len()),
                }
                assert_eq!(store.get_xattr(ino, name).unwrap(), *v);
                assert_eq!(store.xattr_len(ino, name).unwrap(), v.len() as u64);
            }
        };
        check(&store);
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        check(&reloaded);
        // A short value over a spilled one is inline.
        let big = "b".to_string();
        reloaded.set_xattr(ino, &big, b"short").unwrap();
        assert_eq!(xattr_form(&reloaded, ino, &big), Some(XattrValue::Inline(b"short".to_vec())));
        assert_eq!(reloaded.get_xattr(ino, &big).unwrap(), b"short");
        // Names the checks refuse.
        assert!(matches!(store.set_xattr(ino, "", b"v"), Err(MetaError::InvalidName(_))));
        assert!(matches!(store.set_xattr(ino, &"n".repeat(256), b"v"), Err(MetaError::NameTooLong(256))));
        assert!(store.get_xattr(ino, &"n".repeat(2000)).is_err(), "no key above MAX_KEY");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn an_offset_read_reads_the_range() {
        let (_d, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        let big: Vec<u8> = (0..100u32 << 10).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let small: Vec<u8> = (0..50u8).collect();
        store.set_xattr(ino, "user.big", &big).unwrap();
        store.set_xattr(ino, "user.small", &small).unwrap();
        assert!(matches!(xattr_form(&store, ino, "user.big"), Some(XattrValue::Spilled(_))));
        for (name, v) in [("user.big", &big), ("user.small", &small)] {
            let n = v.len();
            assert_eq!(store.xattr_len(ino, name).unwrap(), n as u64);
            assert_eq!(store.read_xattr(ino, name, 0, 16).unwrap(), &v[..16]);
            assert_eq!(store.read_xattr(ino, name, (n / 2) as u64, 20).unwrap(), &v[n / 2..n / 2 + 20]);
            assert_eq!(store.read_xattr(ino, name, (n - 5) as u64, 100).unwrap(), &v[n - 5..], "short");
            assert!(store.read_xattr(ino, name, n as u64 + 1, 10).unwrap().is_empty(), "past the end");
        }
        assert!(matches!(store.xattr_len(ino, "user.none"), Err(MetaError::NotFound(i)) if i == ino));
        assert!(matches!(store.read_xattr(ino, "user.none", 0, 1), Err(MetaError::NotFound(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn delete_inode_drops_pending_and_tree_xattrs() {
        let (_d, store) = make_store();
        let before = store.create_inode(&new_file_meta()).unwrap();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        let after = store.create_inode(&new_file_meta()).unwrap();
        for n in [before, after] {
            for i in 0..3 {
                store.set_xattr(n, &format!("user.n{i}"), b"keep").unwrap();
            }
        }
        // 30 names: past TREE_FLUSH (8), so some are in the tree.
        for i in 0..30 {
            store.set_xattr(ino, &format!("user.x{i:02}"), &[i as u8; 10]).unwrap();
        }
        assert!(store.xattrs.dirty() < 30, "flushes ran");
        assert_eq!(store.list_xattrs(ino).unwrap().len(), 30);
        store.delete_inode(ino).unwrap();
        let names = |s: &DictMetadataStore, n: u64| s.list_xattrs(n).unwrap();
        assert!(names(&store, ino).is_empty());
        let three: Vec<String> = (0..3).map(|i| format!("user.n{i}")).collect();
        assert_eq!(names(&store, before), three);
        assert_eq!(names(&store, after), three);
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert!(names(&reloaded, ino).is_empty());
        assert_eq!(names(&reloaded, before), three);
        assert_eq!(names(&reloaded, after), three);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_names_longer_than_name_max_are_rejected() {
        let (_d, store) = make_store();
        let ok = "a".repeat(255);
        let long = "a".repeat(256);
        let ino = store.create_inode(&new_file_meta()).unwrap();
        assert!(matches!(store.link(1, &long, ino), Err(MetaError::NameTooLong(256))));
        assert!(matches!(store.lookup(1, &long), Err(MetaError::NameTooLong(256))));
        assert!(matches!(store.create_directory(1, &long, &new_dir_meta()), Err(MetaError::NameTooLong(256))));
        store.link(1, &ok, ino).unwrap();
        assert_eq!(store.lookup(1, &ok).unwrap(), ino);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_new_has_root_dir() {
        let (_dir, store) = make_store();
        assert_eq!(store.root_ino(), 1);
        let entries = store.list_directory(1).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"."), ". not found in root: {:?}", names);
        assert!(names.contains(&".."), ".. not found in root: {:?}", names);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_crud() {
        let (_dir, store) = make_store();

        // Create
        let meta = new_file_meta();
        let ino = store.create_inode(&meta).unwrap();
        assert!(ino >= 2, "allocated ino should be >= 2, got {}", ino);

        // Get
        let retrieved = store.get_inode(ino).unwrap();
        assert_eq!(retrieved.ino, ino);
        assert_eq!(retrieved.mode, meta.mode);
        assert_eq!(retrieved.uid, meta.uid);

        // Update
        let mut updated = retrieved.clone();
        updated.size = 4096;
        store.update_inode(&updated).unwrap();
        let after_update = store.get_inode(ino).unwrap();
        assert_eq!(after_update.size, 4096);

        // Delete
        store.delete_inode(ino).unwrap();
        let result = store.get_inode(ino);
        assert!(matches!(result, Err(MetaError::NotFound(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_create_directory_shows_in_parent() {
        let (_dir, store) = make_store();
        let dir_meta = new_dir_meta();
        let ino = store.create_directory(1, "subdir", &dir_meta).unwrap();
        assert!(ino >= 2);

        // Parent should contain the new dir
        let parent_entries = store.list_directory(1).unwrap();
        let found = parent_entries.iter().any(|e| e.name == "subdir" && e.ino == ino);
        assert!(found, "subdir not found in parent: {:?}", parent_entries);

        // New dir should have . and ..
        let sub_entries = store.list_directory(ino).unwrap();
        let names: Vec<&str> = sub_entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"."), ". missing in new dir");
        assert!(names.contains(&".."), ".. missing in new dir");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_lookup_and_link() {
        let (_dir, store) = make_store();

        // Create a file inode
        let file_ino = store.create_inode(&new_file_meta()).unwrap();

        // Link it into root
        store.link(1, "myfile", file_ino).unwrap();

        // Lookup should find it
        let found_ino = store.lookup(1, "myfile").unwrap();
        assert_eq!(found_ino, file_ino);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_unlink_removes_entry() {
        let (_dir, store) = make_store();

        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "toremove", file_ino).unwrap();
        assert!(store.lookup(1, "toremove").is_ok());

        store.unlink(1, "toremove").unwrap();
        let result = store.lookup(1, "toremove");
        assert!(result.is_err(), "entry should be gone after unlink");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_manifest_round_trip() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();

        let blocks: Vec<ObjectKey> = (0..5).map(|i| ObjectKey::example(i as u32)).collect();
        crate::testkit::set_raw_manifest(&store, file_ino, &blocks).unwrap();
        let recovered = store.get_manifest(file_ino).unwrap();
        assert_eq!(recovered, blocks);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_root_ino_is_one() {
        let (_dir, store) = make_store();
        assert_eq!(store.root_ino(), 1);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_commit_returns_nonzero_digest() {
        let (_dir, store) = make_store();
        let digest = store.commit().unwrap();
        assert_ne!(digest, ObjectKey::ZERO, "commit should return non-zero digest");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_delete_nonexistent_returns_not_found() {
        let (_dir, store) = make_store();
        let result = store.delete_inode(9999);
        assert!(matches!(result, Err(MetaError::NotFound(9999))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_create_dir_under_nonexistent_parent_returns_not_found() {
        let (_dir, store) = make_store();
        let result = store.create_directory(9999, "sub", &new_dir_meta());
        // Should be NotFound since ino 9999 does not exist
        assert!(result.is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_create_dir_under_file_returns_not_a_directory() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        let result = store.create_directory(file_ino, "sub", &new_dir_meta());
        assert!(
            matches!(result, Err(MetaError::NotADirectory(_))),
            "expected NotADirectory, got {:?}",
            result.err()
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_set_get() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.set_xattr(file_ino, "user.test", b"myvalue").unwrap();
        let val = store.get_xattr(file_ino, "user.test").unwrap();
        assert_eq!(val, b"myvalue");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_list() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.set_xattr(file_ino, "user.a", b"1").unwrap();
        store.set_xattr(file_ino, "user.b", b"2").unwrap();
        store.set_xattr(file_ino, "security.x", b"3").unwrap();
        let mut names = store.list_xattrs(file_ino).unwrap();
        names.sort();
        assert!(names.contains(&"user.a".to_string()));
        assert!(names.contains(&"user.b".to_string()));
        assert!(names.contains(&"security.x".to_string()));
        assert_eq!(names.len(), 3);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_remove() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.set_xattr(file_ino, "user.k", b"v").unwrap();
        store.remove_xattr(file_ino, "user.k").unwrap();
        let result = store.get_xattr(file_ino, "user.k");
        assert!(result.is_err(), "get after remove should error");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_overwrite() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.set_xattr(file_ino, "user.x", b"first").unwrap();
        store.set_xattr(file_ino, "user.x", b"second").unwrap();
        let val = store.get_xattr(file_ino, "user.x").unwrap();
        assert_eq!(val, b"second");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_on_directory() {
        let (_dir, store) = make_store();
        // Set xattr on the root directory inode (ino=1)
        store.set_xattr(1, "user.dir_attr", b"dir_val").unwrap();
        let val = store.get_xattr(1, "user.dir_attr").unwrap();
        assert_eq!(val, b"dir_val");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_large_value() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        // Value > 31 bytes exercises CAS tree storage
        let large_value: Vec<u8> = (0u8..=127u8).collect();
        store.set_xattr(file_ino, "user.big", &large_value).unwrap();
        let recovered = store.get_xattr(file_ino, "user.big").unwrap();
        assert_eq!(recovered, large_value);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_list_empty() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        let names = store.list_xattrs(file_ino).unwrap();
        assert!(names.is_empty());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_get_not_found() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        let result = store.get_xattr(file_ino, "user.missing");
        assert!(matches!(result, Err(MetaError::NotFound(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_remove_not_found() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        let result = store.remove_xattr(file_ino, "user.nonexistent");
        assert!(result.is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_update_nonexistent_returns_not_found() {
        let (_dir, store) = make_store();
        let mut meta = new_file_meta();
        meta.ino = 9999;
        let result = store.update_inode(&meta);
        assert!(matches!(result, Err(MetaError::NotFound(9999))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_numbers_are_monotonic() {
        let (_dir, store) = make_store();
        let ino1 = store.create_inode(&new_file_meta()).unwrap();
        let ino2 = store.create_inode(&new_file_meta()).unwrap();
        let ino3 = store.create_inode(&new_file_meta()).unwrap();
        assert!(ino1 < ino2);
        assert!(ino2 < ino3);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_link_duplicate_name_rejected() {
        let (_dir, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "dup", ino).unwrap();
        let result = store.link(1, "dup", ino);
        assert!(matches!(result, Err(MetaError::AlreadyExists(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_list_directory_non_dir_returns_error() {
        let (_dir, store) = make_store();
        // Inode 9999 doesn't exist as a directory
        let result = store.list_directory(9999);
        assert!(result.is_err());
    }

    /// The names of `ino` in listing order.
    fn names(store: &DictMetadataStore, ino: u64) -> Vec<String> {
        store.list_directory(ino).unwrap().into_iter().map(|e| e.name).collect()
    }

    /// The stored entry `dir`/`name` (overlay, then tree).
    fn dir_entry(store: &DictMetadataStore, dir: u64, name: &str) -> Option<DirValue> {
        store.dirs.read(&store.trees, &entry_key(dir, name)).unwrap()
    }

    /// The keys of the committed directory tree in the range of `dir`.
    fn tree_dir_keys(store: &DictMetadataStore, dir: u64) -> Vec<Vec<u8>> {
        let (s, e) = dir_range(dir);
        let root = store.dirs.root();
        prolly::range(&store.trees.ctx(), &root, &s, e.as_deref()).unwrap().map(|r| r.unwrap().0).collect()
    }

    // A listing merges the tree with the pending edits of the directory, in
    // name byte order, before a flush, after it and after a reload.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn listing_merges_pending_edits() {
        let (_dir, store) = make_store();
        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        for n in ["c", "a", "b"] {
            let ino = store.create_inode(&new_file_meta()).unwrap();
            store.link(d, n, ino).unwrap();
        }
        store.commit().unwrap();
        assert_eq!(store.dirs.dirty(), 0);
        store.unlink(d, "b").unwrap();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(d, "d", ino).unwrap();
        assert!(store.dirs.dirty() > 0, "the edits are pending");
        let want = [".", "..", "a", "c", "d"];
        assert_eq!(names(&store, d), want);
        let apply = store.apply_lock.lock();
        store.dirs.flush(&store.trees, &apply).unwrap();
        drop(apply);
        assert_eq!(store.dirs.dirty(), 0);
        assert_eq!(names(&store, d), want, "after a flush");
        let root = store.commit().unwrap();
        let re = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(names(&re, d), want, "after a reload");
        assert_eq!(re.lookup(d, "d").unwrap(), ino);
    }

    // `.` and `..` are stored entries; `set_parent` moves `..`; `is_dir`
    // reads `.`.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn dot_and_dotdot_are_entries() {
        let (_dir, store) = make_store();
        let a = store.create_directory(1, "a", &new_dir_meta()).unwrap();
        let b = store.create_directory(a, "b", &new_dir_meta()).unwrap();
        let entries = store.list_directory(b).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].name.as_str(), entries[0].ino), (".", b));
        assert_eq!((entries[1].name.as_str(), entries[1].ino), ("..", a));
        assert_eq!(store.lookup(b, "..").unwrap(), a);
        assert_eq!(store.lookup(b, ".").unwrap(), b);
        assert_eq!(store.lookup(1, "..").unwrap(), 1, "the root is its own parent");
        store.set_parent(b, 1).unwrap();
        assert_eq!(store.lookup(b, "..").unwrap(), 1);
        let f = store.create_inode(&new_file_meta()).unwrap();
        store.link(a, "f", f).unwrap();
        assert!(!store.is_dir(f).unwrap());
        assert!(store.is_dir(b).unwrap() && store.is_dir(1).unwrap());
        assert!(matches!(store.set_parent(f, 1), Err(MetaError::NotADirectory(_))));
        // `.` and `..` are not names a caller can add or remove.
        assert!(matches!(store.unlink(b, "."), Err(MetaError::InvalidName(_))));
        assert!(matches!(store.unlink(b, ".."), Err(MetaError::InvalidName(_))));
        assert!(matches!(store.link(b, ".", f), Err(MetaError::InvalidName(_))));
        assert!(store.is_dir(b).unwrap());
        let root = store.commit().unwrap();
        let re = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(re.lookup(b, "..").unwrap(), 1);
        assert!(re.is_dir(b).unwrap() && !re.is_dir(f).unwrap());
    }

    // A taken name is `AlreadyExists` and a missing one `NotFound`, whether
    // the entry is pending or only in the tree; a lookup or an unlink in a
    // file is `NotADirectory`.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn link_refuses_a_taken_name_and_unlink_a_missing_one() {
        let (_dir, store) = make_store();
        let f = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "pending", f).unwrap();
        assert!(store.dirs.dirty() > 0);
        assert!(matches!(store.link(1, "pending", f), Err(MetaError::AlreadyExists(_))), "pending");
        store.link(1, "tree", f).unwrap();
        store.commit().unwrap();
        assert_eq!(store.dirs.dirty(), 0, "the overlay is empty");
        assert!(matches!(store.link(1, "tree", f), Err(MetaError::AlreadyExists(_))), "in the tree only");
        store.unlink(1, "tree").unwrap();
        assert!(matches!(store.unlink(1, "tree"), Err(MetaError::NotFound(0))), "a pending delete");
        store.link(1, "tree", f).unwrap();
        store.commit().unwrap();
        assert!(matches!(store.unlink(1, "nope"), Err(MetaError::NotFound(0))), "absent from the tree");
        assert!(matches!(store.lookup(1, "nope"), Err(MetaError::NotFound(0))));
        assert!(matches!(store.lookup(f, "x"), Err(MetaError::NotADirectory(_))));
        assert!(matches!(store.unlink(f, "x"), Err(MetaError::NotADirectory(_))));
        assert!(matches!(store.link(f, "x", f), Err(MetaError::NotADirectory(_))));
        assert!(matches!(store.list_directory(f), Err(MetaError::NotADirectory(_))));
        assert!(matches!(store.dir_is_empty(f), Err(MetaError::NotADirectory(_))));
    }

    // The type byte of an entry is the type of the child mode (DT_*).
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn the_entry_type_is_the_child_mode() {
        let (_dir, store) = make_store();
        let f = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100_644)).unwrap();
        store.link(1, "f", f).unwrap();
        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        let l = store.create_inode(&InodeMeta::new_file(0, 0, 0, 0o120_777)).unwrap();
        store.link(1, "l", l).unwrap();
        store.link(1, "ghost", 9999).unwrap();
        assert_eq!(dir_entry(&store, 1, "f"), Some(DirValue { ino: f, kind: 8 }));
        assert_eq!(dir_entry(&store, 1, "d"), Some(DirValue { ino: d, kind: 4 }));
        assert_eq!(dir_entry(&store, 1, "l"), Some(DirValue { ino: l, kind: 10 }));
        assert_eq!(dir_entry(&store, 1, "ghost"), Some(DirValue { ino: 9999, kind: 0 }), "no inode: 0");
        store.commit().unwrap();
        let mut kinds = Vec::new();
        store.for_each_dir_entry(1, &mut |n, _, k| {
            kinds.push((n.to_string(), k));
            ControlFlow::Continue(())
        }).unwrap();
        let want: Vec<(String, u8)> = [(".", 4), ("..", 4), ("d", 4), ("f", 8), ("ghost", 0), ("l", 10)]
            .into_iter().map(|(n, k)| (n.to_string(), k)).collect();
        assert_eq!(kinds, want, "from the tree");
    }

    // `delete_inode` of a directory deletes all of its entries, pending and
    // in the tree, in batches of the flush limit.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn deleting_a_directory_deletes_its_entries() {
        let (_dir, store) = make_store();
        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        let other = store.create_directory(1, "other", &new_dir_meta()).unwrap();
        store.unlink(1, "d").unwrap();
        store.delete_inode(d).unwrap();
        store.commit().unwrap();
        assert!(tree_dir_keys(&store, d).is_empty(), "the `.` and `..` of an empty directory");
        assert!(matches!(store.list_directory(d), Err(MetaError::NotADirectory(_))));
        // A directory with committed and pending names (past `TREE_FLUSH`).
        let big = store.create_directory(1, "big", &new_dir_meta()).unwrap();
        let f = store.create_inode(&new_file_meta()).unwrap();
        for i in 0..30 {
            store.link(big, &format!("n{i:02}"), f).unwrap();
        }
        store.commit().unwrap();
        store.link(big, "late", f).unwrap();
        assert_eq!(tree_dir_keys(&store, big).len(), 32);
        store.delete_inode(big).unwrap();
        store.commit().unwrap();
        assert!(tree_dir_keys(&store, big).is_empty());
        assert_eq!(tree_dir_keys(&store, other).len(), 2, "another directory keeps its entries");
        assert_eq!(names(&store, other), [".", ".."]);
    }

    // An empty name is refused at a create; a 255-byte name links and looks
    // up, a 256-byte one is too long.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn an_empty_name_is_refused() {
        let (_dir, store) = make_store();
        let f = store.create_inode(&new_file_meta()).unwrap();
        assert!(matches!(store.link(1, "", f), Err(MetaError::InvalidName(_))));
        assert!(matches!(store.create_directory(1, "", &new_dir_meta()), Err(MetaError::InvalidName(_))));
        assert!(matches!(store.lookup(1, ""), Err(MetaError::NotFound(0))));
        assert!(matches!(store.unlink(1, ""), Err(MetaError::NotFound(0))));
        let long = "x".repeat(NAME_MAX);
        store.link(1, &long, f).unwrap();
        assert_eq!(store.lookup(1, &long).unwrap(), f);
        let root = store.commit().unwrap();
        let re = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(re.lookup(1, &long).unwrap(), f);
        let longer = "x".repeat(NAME_MAX + 1);
        assert!(matches!(re.link(1, &longer, f), Err(MetaError::NameTooLong(256))));
        assert!(matches!(re.lookup(1, &longer), Err(MetaError::NameTooLong(256))));
    }

    // A directory is empty with only `.` and `..`, also when other names
    // sort before `.` in byte order.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn dir_is_empty_stops_at_the_first_other_name() {
        let (_dir, store) = make_store();
        let d = store.create_directory(1, "d", &new_dir_meta()).unwrap();
        assert!(store.dir_is_empty(d).unwrap());
        let f = store.create_inode(&new_file_meta()).unwrap();
        for n in ["+x", "-a", "!"] {
            store.link(d, n, f).unwrap();
            assert!(!store.dir_is_empty(d).unwrap(), "{n}");
            assert_eq!(names(&store, d)[0], n, "{n} sorts before `.`");
            store.unlink(d, n).unwrap();
            assert!(store.dir_is_empty(d).unwrap(), "{n} removed");
        }
        store.link(d, "z", f).unwrap();
        store.commit().unwrap();
        assert!(!store.dir_is_empty(d).unwrap(), "in the tree");
        store.unlink(d, "z").unwrap();
        assert!(store.dir_is_empty(d).unwrap(), "a pending delete hides it");
        assert!(store.dir_is_empty(1).is_ok_and(|e| !e), "the root has d");
    }

    // ── persistence round-trip tests (Task 2) ─────────────────────────────────

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_commit_and_reload() {
        let (_dir, store) = make_store();

        // Add a file
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "myfile", file_ino).unwrap();
        let blocks: Vec<ObjectKey> = vec![ObjectKey::example(1), ObjectKey::example(2)];
        crate::testkit::set_raw_manifest(&store, file_ino, &blocks).unwrap();

        // Add a subdirectory
        let dir_ino = store.create_directory(1, "subdir", &new_dir_meta()).unwrap();

        // Add xattrs
        store.set_xattr(file_ino, "user.meta", b"mymetavalue").unwrap();
        store.set_xattr(dir_ino, "user.tag", b"important").unwrap();

        // Commit — nodes flushed to disk
        let root_digest = store.commit().unwrap();
        // Clone the Arc<Mutex<StoreIo>> to reload from the same on-disk files
        let io = Arc::clone(store.io());

        // Reload from the same file storage + root digest
        let reloaded = DictMetadataStore::load_from_root(io, &root_digest).unwrap();

        // Verify file inode
        let file_meta = reloaded.get_inode(file_ino).unwrap();
        assert_eq!(file_meta.ino, file_ino);
        assert_eq!(file_meta.mode, 0o644);

        // Verify manifest
        let recovered_blocks = reloaded.get_manifest(file_ino).unwrap();
        assert_eq!(recovered_blocks, blocks);

        // Verify directory
        let entries = reloaded.list_directory(1).unwrap();
        assert!(entries.iter().any(|e| e.name == "myfile" && e.ino == file_ino));
        assert!(entries.iter().any(|e| e.name == "subdir" && e.ino == dir_ino));

        // Verify xattrs
        let val = reloaded.get_xattr(file_ino, "user.meta").unwrap();
        assert_eq!(val, b"mymetavalue");
        let val2 = reloaded.get_xattr(dir_ino, "user.tag").unwrap();
        assert_eq!(val2, b"important");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_stability_across_reload() {
        let (_dir, store) = make_store();

        // Allocate 5 file inodes (inos 2-6)
        let inos: Vec<u64> = (0..5)
            .map(|_| store.create_inode(&new_file_meta()).unwrap())
            .collect();

        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());

        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // All 5 inodes still exist
        for &ino in &inos {
            assert!(reloaded.get_inode(ino).is_ok(), "ino {} missing after reload", ino);
        }

        // Next allocated inode continues from where it left off (no reuse)
        let next_ino = reloaded.create_inode(&new_file_meta()).unwrap();
        for &old_ino in &inos {
            assert_ne!(next_ino, old_ino, "inode {} was reused!", next_ino);
        }
        // next_ino must be > max of previous inos
        let max_ino = *inos.iter().max().unwrap();
        assert!(next_ino > max_ino, "next_ino {} not > max_ino {}", next_ino, max_ino);
    }

    /// The root record is 197 bytes, its five map fields are tree roots
    /// (each object starts with the prolly node magic), and `next_ino` in it
    /// is the allocator value.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn root_record_layout() {
        assert_eq!(root_rec::ROOT_DIR_INO, 0);
        assert_eq!(root_rec::NEXT_INO, 8);
        assert_eq!(root_rec::INODE_DATA, 16);
        assert_eq!(root_rec::DIR_DATA, 49);
        assert_eq!(root_rec::MANIFEST_DATA, 82);
        assert_eq!(root_rec::XATTR_DATA, 115);
        assert_eq!(root_rec::REFCOUNTS, 148);
        assert_eq!(root_rec::LOGICAL_BYTES, 181);
        assert_eq!(root_rec::INODE_COUNT, 189);
        assert_eq!(root_rec::SIZE, 197);

        let (_dir, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(store.root_ino(), "f", ino).unwrap();
        let root = store.commit().unwrap();
        let mut io = NodeReader(Arc::clone(store.io().lock().unwrap().store()));
        let bytes = io.get_object(&root).unwrap();
        assert_eq!(bytes.len(), 197);
        let next = u64::from_le_bytes(bytes[root_rec::NEXT_INO..root_rec::NEXT_INO + 8].try_into().unwrap());
        assert_eq!(next, store.inode_alloc.lock().next_ino());
        assert!(next > ino);
        let cs = Arc::clone(store.io().lock().unwrap().store());
        for off in [root_rec::INODE_DATA, root_rec::DIR_DATA, root_rec::MANIFEST_DATA,
                    root_rec::XATTR_DATA, root_rec::REFCOUNTS] {
            let node = cs.read(&crate::store_io::to_id(&parse_key(&bytes[off..off + KEY_BYTES]))).unwrap();
            assert_eq!(node[..4], prolly::NODE_MAGIC, "field at {off}");
        }
    }

    /// The root record of an interim build of format 8 (its five fields are
    /// flat maps: plain values) is refused with `FLAT_MAPS_REFUSED`, also
    /// when only one field is flat, and also for an empty flat map.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn an_interim_flat_map_root_is_refused() {
        let (_dir, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(store.root_ino(), "f", ino).unwrap();
        let good = store.commit().unwrap();
        let cs = Arc::clone(store.io().lock().unwrap().store());
        let tree_root = crate::store_io::get_object(&cs, &good).unwrap();
        let fields = [root_rec::INODE_DATA, root_rec::DIR_DATA, root_rec::MANIFEST_DATA,
                      root_rec::XATTR_DATA, root_rec::REFCOUNTS];
        let flat = |i: usize| crate::store_io::put_value(&cs, format!("flat map {i}: 8-byte rows").as_bytes()).unwrap();
        let refused = |bytes: &[u8], field: &str| {
            let root = crate::store_io::put_object(&cs, crate::kinds::K_ROOT, bytes).unwrap();
            let r = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root);
            assert!(
                matches!(&r, Err(MetaError::Corrupted(m)) if m.starts_with(FLAT_MAPS_REFUSED) && m.contains(field)),
                "{field}: {:?}", r.err()
            );
        };

        // All five fields flat (the interim build).
        let mut all = tree_root.clone();
        for (i, off) in fields.iter().enumerate() {
            all[*off..*off + KEY_BYTES].copy_from_slice(&flat(i).0);
        }
        assert_eq!(all.len(), root_rec::SIZE);
        refused(&all, "inode_data");

        // One flat field, four tree fields: each field is checked.
        for (name, off) in ["inode_data", "dir_data", "manifest_data", "xattr_data", "refcounts"].iter().zip(fields) {
            let mut one = tree_root.clone();
            one[off..off + KEY_BYTES].copy_from_slice(&flat(9).0);
            refused(&one, name);
        }

        // An empty flat map (no bytes) is refused the same way.
        let mut empty = tree_root.clone();
        empty[root_rec::DIR_DATA..root_rec::DIR_DATA + KEY_BYTES]
            .copy_from_slice(&crate::store_io::put_value(&cs, &[]).unwrap().0);
        refused(&empty, "dir_data");

        // The real root still loads.
        DictMetadataStore::load_from_root(Arc::clone(store.io()), &good).unwrap();
    }

    /// A root record of the old size (two inode maps) is refused, not misread.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_230_byte_root_record_is_refused() {
        let (_dir, store) = make_store();
        let old = crate::store_io::to_key(store.io().lock().unwrap().store().put(&[0u8; 230]).unwrap());
        let r = DictMetadataStore::load_from_root(Arc::clone(store.io()), &old);
        assert!(matches!(&r, Err(MetaError::Corrupted(m)) if m.contains("expected 197 bytes, got 230")));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_directory_stable_across_reload() {
        let (_dir, store) = make_store();
        let sub1 = store.create_directory(1, "alpha", &new_dir_meta()).unwrap();
        let sub2 = store.create_directory(1, "beta", &new_dir_meta()).unwrap();
        let _sub3 = store.create_directory(sub1, "gamma", &new_dir_meta()).unwrap();

        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let entries = reloaded.list_directory(1).unwrap();
        assert!(entries.iter().any(|e| e.name == "alpha" && e.ino == sub1));
        assert!(entries.iter().any(|e| e.name == "beta" && e.ino == sub2));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_manifest_stable_across_reload() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        let blocks: Vec<ObjectKey> = (0..10).map(|i| ObjectKey::example(i as u32)).collect();
        crate::testkit::set_raw_manifest(&store, file_ino, &blocks).unwrap();

        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        let recovered = reloaded.get_manifest(file_ino).unwrap();
        assert_eq!(recovered, blocks);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_xattr_stable_across_reload() {
        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.set_xattr(file_ino, "user.k1", b"val1").unwrap();
        store.set_xattr(file_ino, "user.k2", b"val2").unwrap();

        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        assert_eq!(reloaded.get_xattr(file_ino, "user.k1").unwrap(), b"val1");
        assert_eq!(reloaded.get_xattr(file_ino, "user.k2").unwrap(), b"val2");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_filestorage_persistence_round_trip() {
        // This test proves POSIX-10: inode numbers are stable across a full
        // commit + load_from_root cycle backed by file storage.

        let (_dir, store) = make_store();
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "file.txt", file_ino).unwrap();
        let blocks: Vec<ObjectKey> = vec![ObjectKey::example(0xAB)];
        crate::testkit::set_raw_manifest(&store, file_ino, &blocks).unwrap();
        store.set_xattr(file_ino, "user.tag", b"important").unwrap();

        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());

        // Load metadata from the same on-disk file storage
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // Verify all data intact
        let meta = reloaded.get_inode(file_ino).unwrap();
        assert_eq!(meta.ino, file_ino);

        let found_ino = reloaded.lookup(1, "file.txt").unwrap();
        assert_eq!(found_ino, file_ino);

        let recovered = reloaded.get_manifest(file_ino).unwrap();
        assert_eq!(recovered, blocks);

        let tag = reloaded.get_xattr(file_ino, "user.tag").unwrap();
        assert_eq!(tag, b"important");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_empty_store_commit_reload() {
        let (_dir, store) = make_store();
        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());

        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // Root dir still exists with . and ..
        assert_eq!(reloaded.root_ino(), 1);
        let entries = reloaded.list_directory(1).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&"."), ". missing after reload");
        assert!(names.contains(&".."), ".. missing after reload");
    }

    /// Verify that content pushed into `store.io()` via `put_node` is
    /// accessible after a commit + `load_from_root` cycle.
    ///
    /// This proves the seed command's design is sound: file content and metadata
    /// can share the same Io backend, and nothing is lost on a round-trip.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_io_accessor_content_survives_reload() {
        let (_dir, store) = make_store();

        // Push content bytes into the store's io via put_node.
        let content = b"hello, SliceFS content round-trip test!";
        let content_digest: ObjectKey = {
            let mut io_guard = store.io().lock().unwrap();
            let mut fsa = &mut *io_guard;
            (&mut fsa).put_node(content)
        };

        // Create a file inode and attach the content digest as its manifest.
        let file_ino = store.create_inode(&new_file_meta()).unwrap();
        store.link(1, "content.txt", file_ino).unwrap();
        store.set_manifest(file_ino, &[content_digest]).unwrap();

        // Commit then reload from same file storage.
        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());

        // Reload the metadata store from the same file storage.
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        // Verify manifest lookup still returns the same digest.
        let manifest = reloaded.get_manifest(file_ino).unwrap();
        assert_eq!(manifest, vec![content_digest]);

        // Verify the content bytes are retrievable from the node store via get_node.
        let mut io_guard = reloaded.io().lock().unwrap();
        let read_back = (*io_guard).get_node(&content_digest).expect("content missing");
        assert_eq!(read_back, content.as_slice());
    }

    // ── Saturating refcount tests (FIX-01) ────────────────────────────────────

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_refcount_saturates() {
        let (_dir, store) = make_store();
        let digest: ObjectKey = ObjectKey::example(0xDE);

        // Manually set refcount to u64::MAX - 1
        store.refcounts.write(digest, Some(u64::MAX - 1));

        // One more increment brings it to u64::MAX
        store.increment_refcount(&digest);
        assert_eq!(store.get_refcount(&digest), u64::MAX,
            "refcount should be u64::MAX after increment from MAX-1");

        // Another increment must stay at u64::MAX (not wrap to 0)
        store.increment_refcount(&digest);
        assert_eq!(store.get_refcount(&digest), u64::MAX,
            "refcount at u64::MAX must not wrap on increment");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_refcount_decrement_saturated() {
        let (_dir, store) = make_store();
        let digest: ObjectKey = ObjectKey::example(0xAB);

        // Set refcount to u64::MAX directly
        store.refcounts.write(digest, Some(u64::MAX));

        // Decrement must be a no-op for saturated blocks
        store.decrement_refcount(&digest);
        assert_eq!(store.get_refcount(&digest), u64::MAX,
            "decrement on saturated (u64::MAX) refcount must be a no-op — block is immortal");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_saturated_refcount_count() {
        let (_dir, store) = make_store();
        let d1: ObjectKey = ObjectKey::example(0x01);
        let d2: ObjectKey = ObjectKey::example(0x02);
        let d3: ObjectKey = ObjectKey::example(0x03);
        let d4: ObjectKey = ObjectKey::example(0x04);
        let d5: ObjectKey = ObjectKey::example(0x05);

        store.refcounts.write(d1, Some(u64::MAX)); // saturated
        store.refcounts.write(d2, Some(u64::MAX)); // saturated
        store.refcounts.write(d3, Some(5));        // normal
        store.refcounts.write(d4, Some(2));        // normal
        store.refcounts.write(d5, Some(1));        // normal

        assert_eq!(store.saturated_refcount_count().unwrap(), 2,
            "should count exactly 2 saturated refcounts");
        // The same from the tree after a commit, and with pending edits on
        // top: d1 is hidden by a delete, d2 by a normal count, d3 saturates
        // in the overlay only.
        store.commit().unwrap();
        assert_eq!(store.refcounts.dirty(), 0);
        assert_eq!(store.saturated_refcount_count().unwrap(), 2, "from the tree");
        store.refcounts.write(d1, None);
        store.refcounts.write(d2, Some(7));
        store.refcounts.write(d3, Some(u64::MAX));
        assert_eq!(store.saturated_refcount_count().unwrap(), 1, "pending edits hide tree entries");
        let d6 = ObjectKey::example(0x06);
        store.refcounts.write(d6, Some(u64::MAX));
        assert_eq!(store.saturated_refcount_count().unwrap(), 2);
    }

    /// A refcount change reads the tree once and writes one edit; a
    /// decrement of an absent key, or of a saturated one, writes none; a
    /// count of 0 is deleted from the tree.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn refcount_changes_follow_the_tree() {
        let (_dir, store) = make_store();
        store.test_set_tree_flush(usize::MAX);
        let (a, b) = (ObjectKey::example(0x10), ObjectKey::example(0x11));
        store.decrement_refcount(&a);
        assert_eq!(store.refcounts.dirty(), 0, "no edit for an absent key");
        store.increment_refcount(&a);
        store.increment_refcount(&a);
        store.increment_refcount(&b);
        store.commit().unwrap();
        assert_eq!(store.refcounts.dirty(), 0);
        let rec = store.io().lock().unwrap().get_object(&store.current_root().unwrap()).unwrap();
        let tree = crate::store_io::to_id(&parse_key(&rec[root_rec::REFCOUNTS..root_rec::REFCOUNTS + KEY_BYTES]));
        let cs = Arc::clone(&store.cs);
        assert_eq!(prolly::get(&cs, &tree, &a.0).unwrap(), Some(2u64.to_le_bytes().to_vec()), "8 bytes LE");
        // From the tree: one edit each.
        store.decrement_refcount(&a);
        store.decrement_refcount(&b);
        assert_eq!(store.refcounts.dirty(), 2);
        assert_eq!((store.get_refcount(&a), store.get_refcount(&b)), (1, 0));
        // A tombstone counts as 0: a decrement changes nothing.
        store.decrement_refcount(&b);
        assert_eq!(store.get_refcount(&b), 0);
        store.commit().unwrap();
        let rec = store.io().lock().unwrap().get_object(&store.current_root().unwrap()).unwrap();
        let tree = crate::store_io::to_id(&parse_key(&rec[root_rec::REFCOUNTS..root_rec::REFCOUNTS + KEY_BYTES]));
        assert_eq!(prolly::count(&prolly::Ctx::uncached(&cs), &tree).unwrap(), 1, "the count of 0 is deleted");
        // Saturated in the tree: a decrement writes nothing.
        store.refcounts.write(b, Some(u64::MAX));
        store.commit().unwrap();
        store.decrement_refcount(&b);
        store.increment_refcount(&b);
        assert_eq!(store.refcounts.dirty(), 0);
        assert_eq!(store.get_refcount(&b), u64::MAX);
    }

    // ── inode_count AtomicU64 tests (FIX-02 store layer) ─────────────────────

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_count_empty() {
        let (_dir, store) = make_store();
        // Fresh store has root inode (ino=1) — count should be 1
        assert_eq!(store.inode_count(), 1,
            "fresh store should have inode_count == 1 (root inode)");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_count_tracks_lifecycle() {
        let (_dir, store) = make_store();
        // Create 3 inodes (inos 2, 3, 4) — total = 1 root + 3 = 4
        store.create_inode(&new_file_meta()).unwrap();
        store.create_inode(&new_file_meta()).unwrap();
        let ino3 = store.create_inode(&new_file_meta()).unwrap();
        assert_eq!(store.inode_count(), 4,
            "after creating 3 inodes, count should be 4 (root + 3)");

        // Delete one -> should be 3
        store.delete_inode(ino3).unwrap();
        assert_eq!(store.inode_count(), 3,
            "after deleting 1 inode, count should be 3");
    }

    // D-05: four threads that each add 1 to nlinks 500 times lose no change.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn atomic_modify_inode_loses_no_change() {
        let (_d, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        let start = store.get_inode(ino).unwrap().nlinks;
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..500 {
                        store.modify_inode(ino, |m| m.nlinks += 1).unwrap();
                    }
                });
            }
        });
        assert_eq!(store.get_inode(ino).unwrap().nlinks, start + 2000);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn missing_inode_modify_inode_is_not_found_and_creates_nothing() {
        let (_d, store) = make_store();
        assert!(matches!(store.modify_inode(99, |m| m.size = 5), Err(MetaError::NotFound(99))));
        assert!(matches!(store.get_inode(99), Err(MetaError::NotFound(99))));
        assert_eq!(store.inode_count(), 1);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn size_change_in_modify_inode_moves_logical_bytes() {
        let (_d, store) = make_store();
        let ino = store.create_inode(&new_file_meta()).unwrap();
        store.modify_inode(ino, |m| m.size = 1000).unwrap();
        assert_eq!(store.logical_bytes(), 1000);
        store.modify_inode(ino, |m| m.size = 300).unwrap();
        assert_eq!(store.logical_bytes(), 300);
        assert_eq!(store.modify_inode(ino, |m| m.size).unwrap(), 300);
    }

    // D-08 (store side): a create with a given number.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn create_inode_at_takes_the_number_and_raises_the_allocator() {
        let (_d, store) = make_store();
        assert_eq!(store.create_inode_at(7, &new_file_meta()).unwrap(), 7);
        assert_eq!(store.get_inode(7).unwrap().ino, 7);
        assert!(store.create_inode(&new_file_meta()).unwrap() >= 8);
        assert!(matches!(store.create_inode_at(7, &new_file_meta()), Err(MetaError::AlreadyExists(7))));
        assert!(matches!(store.create_inode_at(1, &new_file_meta()), Err(MetaError::AlreadyExists(1))));
        // Taken after a commit and a reload too (the inode tree has it).
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert!(matches!(reloaded.create_inode_at(7, &new_file_meta()), Err(MetaError::AlreadyExists(7))));
        assert_eq!(store.inode_count(), 3);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn create_directory_at_adds_the_entry_or_nothing() {
        let (_d, store) = make_store();
        let root_links = store.get_inode(1).unwrap().nlinks;
        assert_eq!(store.create_directory_at(1, "d", 9, &new_dir_meta()).unwrap(), 9);
        assert_eq!(store.lookup(1, "d").unwrap(), 9);
        let names: Vec<(String, u64)> = store.list_directory(9).unwrap().into_iter().map(|e| (e.name, e.ino)).collect();
        assert!(names.contains(&(".".into(), 9)) && names.contains(&("..".into(), 1)), "{names:?}");
        assert_eq!(store.get_inode(1).unwrap().nlinks, root_links + 1);
        assert!(store.create_directory(1, "e", &new_dir_meta()).unwrap() >= 10);
        let count = store.inode_count();
        // A taken number: nothing is added.
        assert!(matches!(store.create_directory_at(1, "x", 9, &new_dir_meta()), Err(MetaError::AlreadyExists(9))));
        assert!(store.lookup(1, "x").is_err());
        // An existing name: the number stays free, nothing is added.
        assert!(store.create_directory_at(1, "d", 20, &new_dir_meta()).is_err());
        assert!(matches!(store.get_inode(20), Err(MetaError::NotFound(20))));
        assert_eq!(store.lookup(1, "d").unwrap(), 9);
        assert_eq!(store.inode_count(), count);
        assert_eq!(store.get_inode(1).unwrap().nlinks, root_links + 2);
    }

    /// A new directory is a directory whatever type bits its meta has:
    /// with none, and with the bits of a regular file (OR-ing S_IFDIR into
    /// S_IFREG would give S_IFSOCK). `.` and `..` are not names to create.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn create_directory_sets_the_directory_type() {
        let (_d, store) = make_store();
        for (name, mode) in [("plain", 0o755), ("was-file", 0o100_644)] {
            let meta = InodeMeta { mode, ..new_dir_meta() };
            let ino = store.create_directory(1, name, &meta).unwrap();
            let got = store.get_inode(ino).unwrap().mode;
            assert_eq!(got & S_IFMT, S_IFDIR, "{name}: mode {got:o}");
            assert_eq!(got & 0o7777, mode & 0o7777, "{name}: the permission bits stay");
        }
        for bad in [".", ".."] {
            assert!(matches!(store.create_directory(1, bad, &new_dir_meta()), Err(MetaError::InvalidName(_))), "{bad}");
        }
    }

    /// A store on a `MemShared` chunk store (for its hold knobs); also its `io`.
    fn mem_store(mem: &Arc<storage::mem_shared::MemShared>) -> (Arc<Mutex<StoreIo>>, DictMetadataStore) {
        let cs = chunk_store::ChunkStore::on_mem(mem.clone(), crate::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::new(cs))));
        (Arc::clone(&io), DictMetadataStore::new(io))
    }

    /// [`mem_store`] with packs of 2 objects, so a put seals a pack at once
    /// (a seal is the write that a fault can fail).
    fn mem_store_small(mem: &Arc<storage::mem_shared::MemShared>) -> (Arc<Mutex<StoreIo>>, Arc<chunk_store::ChunkStore>, DictMetadataStore) {
        let cs = chunk_store::ChunkStore::on_mem_tuned(mem.clone(), crate::refs::options(), |t| {
            t.pack_bytes = 64 << 10;
            t.max_object = 16 << 10;
            t.pack_objects = 2;
        })
        .unwrap();
        let cs = Arc::new(cs);
        let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::clone(&cs))));
        (Arc::clone(&io), cs, DictMetadataStore::new(io))
    }

    /// The longest wait of a test for one step.
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

    /// Waits until `held()` calls are parked at a hold of the backend, at most
    /// `limit`. True when they are.
    fn wait_held(held: impl Fn() -> usize, n: usize, limit: std::time::Duration) -> bool {
        let end = std::time::Instant::now() + limit;
        while held() < n {
            if std::time::Instant::now() >= end {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        true
    }

    // LOCK-01: thread A looks up a name in a directory whose tree leaf is
    // not cached, and its pack read is held. Thread B changes a cached
    // inode, creates one, and looks up a name in another directory (cached
    // nodes): none of it waits for A.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn cold_dir_read_does_not_block_other_inodes() {
        use std::sync::mpsc;
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (io, store) = mem_store(&mem);
        let a_dir = store.create_directory(1, "a", &new_dir_meta()).unwrap();
        let b_dir = store.create_directory(1, "b", &new_dir_meta()).unwrap();
        let f = store.create_inode(&new_file_meta()).unwrap();
        store.link(a_dir, "n", f).unwrap();
        // Many names in `a`, so its entries and those of `b` are in other
        // leaves of the directory tree.
        for i in 0..2000 {
            store.link(a_dir, &format!("p{i:04}"), f).unwrap();
        }
        store.link(b_dir, "m", f).unwrap();
        let root = store.commit().unwrap();
        let dirs = crate::store_io::to_id(&parse_key(&store.reader().get_object(&root).unwrap()[root_rec::DIR_DATA..root_rec::DIR_DATA + KEY_BYTES]));
        assert!(prolly::height(&prolly::Ctx::uncached(&store.cs), &dirs).unwrap() >= 2, "more than one leaf");
        // A new store from the root, with an empty node cache.
        let cs = Arc::clone(lock_stats::lock(&io, Site::Io).store());
        let io = Arc::new(Mutex::new(StoreIo::new("mem", cs)));
        let store = DictMetadataStore::load_from_root(io, &root).unwrap();
        assert_eq!(store.lookup(b_dir, "m").unwrap(), f);
        store.get_inode(f).unwrap();
        mem.hold_reads(true);
        std::thread::scope(|s| {
            let (ta, ra) = mpsc::channel();
            let store = &store;
            s.spawn(move || {
                let _ = ta.send(store.lookup(a_dir, "n"));
            });
            let parked = wait_held(|| mem.held_reads(), 1, LIMIT);
            let (tb, rb) = mpsc::channel();
            s.spawn(move || {
                let changed = store.modify_inode(f, |m| m.nlinks += 1).is_ok();
                let created = store.create_inode(&new_file_meta()).is_ok();
                let _ = tb.send((changed, created, store.lookup(b_dir, "m").ok()));
            });
            let b = rb.recv_timeout(LIMIT);
            let a_waited = ra.try_recv().is_err();
            mem.hold_reads(false);
            assert!(mem.fired(storage::mem_shared::Switch::HoldReads) > 0, "a pack read was parked");
            assert!(parked, "A is in the held pack read");
            assert_eq!(b.expect("B finished while A loaded a cold directory"), (true, true, Some(f)));
            assert!(a_waited, "A was still in the cold load while B ran");
            assert_eq!(ra.recv_timeout(LIMIT).expect("A ends after the release").unwrap(), f);
        });
    }

    /// Flush the inode tree of `store` now (as the hot path does at the
    /// limit).
    fn flush_inode_tree(store: &DictMetadataStore) {
        let apply = store.apply_lock.lock();
        store.inodes.flush(&store.trees, &apply).unwrap();
    }

    // Pitfall 7: a flush installed a tree root with inode X, and X is
    // deleted before the flush settles the overlay (the flush hook runs
    // there). The settle must not drop the pending delete and bring X back.
    // The hook runs on this thread: no timing.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn flush_install_does_not_resurrect_a_deleted_inode() {
        let (_d, store) = make_store();
        let store = Arc::new(store);
        let x = store.create_inode(&new_file_meta()).unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        {
            let (weak, ran) = (Arc::downgrade(&store), Arc::clone(&ran));
            store.inodes.set_flush_hook(Some(Arc::new(move || {
                let st = weak.upgrade().unwrap();
                // In the window: the new root has X, the overlay is not settled.
                assert!(prolly::get_in(&st.trees.ctx(), &st.inodes.root(), &x.to_be_bytes()).unwrap().is_some());
                st.delete_inode(x).unwrap();
                ran.store(true, Ordering::SeqCst);
            })));
        }
        flush_inode_tree(&store);
        store.inodes.set_flush_hook(None);
        assert!(ran.load(Ordering::SeqCst));
        assert!(matches!(store.get_inode(x), Err(MetaError::NotFound(_))));
        assert_eq!(store.inodes.dirty(), 1, "the delete is still pending");
        flush_inode_tree(&store);
        assert!(matches!(store.get_inode(x), Err(MetaError::NotFound(_))));
        assert!(prolly::get_in(&store.trees.ctx(), &store.inodes.root(), &x.to_be_bytes()).unwrap().is_none());
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert!(matches!(reloaded.get_inode(x), Err(MetaError::NotFound(_))));
    }

    // A commit took X (size 1) at its cut, then X changed (size 2) before
    // the commit installs its root (no flush runs in between: the commit is
    // prepared). The install of the older value must not hide the newer
    // change. The same in a flush: X changes (size 3) between the install
    // and the settle (the flush hook).
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn late_older_install_does_not_overwrite_a_newer_change() {
        let (_d, store) = make_store();
        let store = Arc::new(store);
        let x = store.create_inode(&new_file_meta()).unwrap();
        store.modify_inode(x, |m| m.size = 1).unwrap();
        let p = store.begin_commit().unwrap();
        store.modify_inode(x, |m| m.size = 2).unwrap();
        store.finish_commit(p).unwrap();
        assert_eq!(store.get_inode(x).unwrap().size, 2);
        assert_eq!(store.inodes.dirty(), 1, "the newer change stays pending");
        flush_inode_tree(&store);
        assert_eq!(store.inodes.dirty(), 0);
        assert_eq!(store.get_inode(x).unwrap().size, 2, "from the tree");
        {
            let weak = Arc::downgrade(&store);
            store.inodes.set_flush_hook(Some(Arc::new(move || {
                weak.upgrade().unwrap().modify_inode(x, |m| m.size = 3).unwrap();
            })));
        }
        store.modify_inode(x, |m| m.size = 4).unwrap();
        flush_inode_tree(&store);
        store.inodes.set_flush_hook(None);
        assert_eq!(store.get_inode(x).unwrap().size, 3);
        assert_eq!(store.inodes.dirty(), 1);
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(reloaded.get_inode(x).unwrap().size, 3);
        assert_eq!(reloaded.logical_bytes(), 3);
    }

    // A `modify_inode` that misses the overlay reads the tree; a flush that
    // moves the root between that read and the check under the lock (the
    // read hook) makes it read again: the change is made on the newest
    // value, not on the one it read first.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_cold_inode_read_racing_a_flush_is_not_stale() {
        let (_d, store) = make_store();
        let store = Arc::new(store);
        let x = store.create_inode(&new_file_meta()).unwrap();
        store.commit().unwrap();
        assert_eq!(store.inodes.dirty(), 0, "x is only in the tree");
        let start = store.get_inode(x).unwrap().nlinks;
        {
            let weak = Arc::downgrade(&store);
            store.inodes.set_read_hook(Arc::new(move || {
                let st = weak.upgrade().unwrap();
                // Another change of x, flushed: the root moves and x leaves
                // the overlay.
                st.modify_inode(x, |m| m.nlinks += 10).unwrap();
                flush_inode_tree(&st);
                assert_eq!(st.inodes.dirty(), 0);
            }));
        }
        let generation = store.inodes.generation();
        store.modify_inode(x, |m| m.nlinks += 1).unwrap();
        assert!(store.inodes.generation() > generation, "a flush ran in the window");
        assert_eq!(store.get_inode(x).unwrap().nlinks, start + 11);
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(reloaded.get_inode(x).unwrap().nlinks, start + 11);
    }

    // `create_inode_at` probes the tree with no lock held. A rival that takes
    // the same number and is flushed between the probe and the check (the
    // read hook) moves the tree: the check sees an older generation, probes
    // again and finds the number taken. With the stale probe ("absent") the
    // second create would overwrite the rival's inode.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn create_inode_at_probes_again_when_the_tree_moves() {
        let (_d, store) = make_store();
        let store = Arc::new(store);
        let x = store.create_inode(&new_file_meta()).unwrap() + 100;
        let count = store.inode_count();
        let ran = Arc::new(AtomicBool::new(false));
        {
            let weak = Arc::downgrade(&store);
            let ran = Arc::clone(&ran);
            store.inodes.set_read_hook(Arc::new(move || {
                let st = weak.upgrade().unwrap();
                let mut rival = new_file_meta();
                rival.size = 7;
                assert_eq!(st.create_inode_at(x, &rival).unwrap(), x);
                flush_inode_tree(&st);
                assert_eq!(st.inodes.dirty(), 0, "the rival is only in the tree");
                ran.store(true, Ordering::SeqCst);
            }));
        }
        let generation = store.inodes.generation();
        assert!(matches!(store.create_inode_at(x, &new_file_meta()), Err(MetaError::AlreadyExists(n)) if n == x));
        assert!(ran.load(Ordering::SeqCst), "the hook ran between the probe and the check");
        assert!(store.inodes.generation() > generation, "a flush ran in the window");
        assert_eq!(store.get_inode(x).unwrap().size, 7, "the rival's inode is kept");
        assert_eq!(store.inode_count(), count + 1);
        assert_eq!(store.logical_bytes(), 7);
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(reloaded.get_inode(x).unwrap().size, 7);
        assert_eq!(reloaded.inode_count(), count + 1);
    }

    // `create_inode_at` probes the tree: an inode that is only in the tree
    // (after a commit) is taken; a number whose delete is pending is free.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn create_inode_at_refuses_a_number_in_the_tree() {
        let (_d, store) = make_store();
        let x = store.create_inode(&new_file_meta()).unwrap();
        store.commit().unwrap();
        assert_eq!(store.inodes.dirty(), 0, "the overlay is empty");
        assert!(matches!(store.create_inode_at(x, &new_file_meta()), Err(MetaError::AlreadyExists(n)) if n == x));
        assert!(matches!(store.create_inode_at(1, &new_file_meta()), Err(MetaError::AlreadyExists(1))));
        let count = store.inode_count();
        store.delete_inode(x).unwrap();
        let mut meta = new_file_meta();
        meta.size = 5;
        assert_eq!(store.create_inode_at(x, &meta).unwrap(), x, "a pending delete frees the number");
        assert_eq!(store.get_inode(x).unwrap().size, 5);
        assert_eq!((store.inode_count(), store.logical_bytes()), (count, 5));
        assert!(matches!(store.create_inode_at(x, &new_file_meta()), Err(MetaError::AlreadyExists(_))));
        let root = store.commit().unwrap();
        let reloaded = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(reloaded.get_inode(x).unwrap().size, 5);
        assert!(reloaded.create_inode(&new_file_meta()).unwrap() > x);
    }

    // The leaf value of an inode is its inline record: 56 bytes with no
    // rdev or atime, 72 with one; another length is corrupt.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn an_inode_value_is_56_or_72_bytes() {
        let (_d, store) = make_store();
        let plain = store.create_inode(&new_file_meta()).unwrap();
        let dev = store.create_inode(&InodeMeta { rdev: 0x0102, mode: 0o020_644, ..new_file_meta() }).unwrap();
        store.commit().unwrap();
        let leaf = |ino: u64| prolly::get_in(&store.trees.ctx(), &store.inodes.root(), &ino.to_be_bytes()).unwrap().unwrap();
        assert_eq!(leaf(plain).len(), 56);
        assert_eq!(leaf(dev).len(), 72);
        assert_eq!(crate::inode::deserialize_inode(&leaf(dev)).unwrap(), store.get_inode(dev).unwrap());
        for bad in [0usize, 55, 57, 60, 71, 73] {
            let (root, _) = prolly::build(&store.cs, prolly::Config::DEFAULT, [(7u64.to_be_bytes().to_vec(), vec![0u8; bad])]).unwrap();
            let m: MapTree<u64, InodeMeta> = MapTree::new("inode_data", Site::InodeData, root);
            let e = m.read(&store.trees, &7).unwrap_err();
            assert!(matches!(&e, MetaError::Corrupted(t) if t.contains("inode_data tree")), "{bad}: {e}");
            assert!(inode_leaf(&[0; 8], &vec![0u8; bad]).is_err(), "{bad}");
        }
        assert!(inode_leaf(&[0; 7], &[0; 56]).is_err(), "short key");
        assert!(inode_leaf(&[0; 8], &[0; 56]).is_ok() && inode_leaf(&[0; 8], &[0; 72]).is_ok());
    }

    // LOCK-01: thread A reads a manifest node and its pack read is held.
    // Thread B changes another inode and stores another manifest: no
    // `StoreIo` lock (or other lock) makes it wait for A.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn manifest_read_does_not_block_inode_changes() {
        use std::sync::mpsc;
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (io, store) = mem_store(&mem);
        let f1 = store.create_inode(&new_file_meta()).unwrap();
        let f2 = store.create_inode(&new_file_meta()).unwrap();
        crate::testkit::set_raw_manifest(&store, f1, &[ObjectKey::example(1)]).unwrap();
        let root = store.commit().unwrap();
        let store = DictMetadataStore::load_from_root(io, &root).unwrap();
        store.get_inode(f2).unwrap();
        mem.hold_reads(true);
        std::thread::scope(|s| {
            let store = &store;
            let (ta, ra) = mpsc::channel();
            s.spawn(move || {
                let _ = ta.send(store.get_manifest(f1));
            });
            let parked = wait_held(|| mem.held_reads(), 1, LIMIT);
            let (tb, rb) = mpsc::channel();
            s.spawn(move || {
                let changed = store.modify_inode(f2, |m| m.size = 10).is_ok();
                let stored = crate::testkit::set_raw_manifest(store, f2, &[ObjectKey::example(2)]).is_ok();
                let _ = tb.send((changed, stored));
            });
            let b = rb.recv_timeout(LIMIT);
            let a_waited = ra.try_recv().is_err();
            mem.hold_reads(false);
            assert!(mem.fired(storage::mem_shared::Switch::HoldReads) > 0, "a pack read was parked");
            assert!(parked, "A is in the held pack read");
            assert_eq!(b.expect("B finished while A read a manifest"), (true, true));
            assert!(a_waited, "A was still in the manifest read while B ran");
            let got = ra.recv_timeout(LIMIT).expect("A ends after the release").unwrap();
            assert_eq!(got, vec![ObjectKey::example(1)]);
        });
        assert_eq!(store.get_manifest(f2).unwrap(), vec![ObjectKey::example(2)]);
    }

    // T-19-10: a node put error on the hot path is returned by the next
    // commit; and a commit syncs every node that the hot path put.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn hot_path_put_error_fails_the_next_commit_and_puts_are_synced() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, _cs, store) = mem_store_small(&mem);
        let f = store.create_inode(&new_file_meta()).unwrap();
        store.commit().unwrap();
        // With no space, the put of a manifest that fills the open pack seals
        // it, and the write of the pack fails: the store keeps that error.
        mem.set_space_left(Some(0));
        for k in 1..=6 {
            crate::testkit::set_raw_manifest(&store, f, &[ObjectKey::example(k)]).unwrap();
        }
        mem.set_space_left(None);
        assert!(mem.fired(storage::mem_shared::Switch::SpaceLeft) > 0, "a pack write failed");
        assert!(store.commit().is_err(), "the kept put error fails the commit");
        crate::testkit::set_raw_manifest(&store, f, &[ObjectKey::example(2)]).unwrap();
        let root = store.commit().unwrap();
        // Only what is durable is left after a crash: the root and the
        // manifest that the hot path put must read back.
        mem.crash();
        assert!(mem.fired(storage::mem_shared::Switch::Crash) > 0);
        let cs = chunk_store::ChunkStore::on_mem(mem.clone(), crate::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new("mem", Arc::new(cs))));
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();
        assert_eq!(reloaded.get_manifest(f).unwrap(), vec![ObjectKey::example(2)]);
    }

    // Review 26 A-WR-02: a refcount change that a tree read error dropped
    // is never saved as a wrong count: no later commit of this store
    // succeeds (a reload replays the write log on the last good root).
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_dropped_refcount_change_is_never_committed() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (io, store) = mem_store(&mem);
        let k = ObjectKey::example(5);
        store.increment_refcount(&k);
        let root = store.commit().unwrap();
        // A new store from the root, with an empty node cache.
        let cs = Arc::clone(lock_stats::lock(&io, Site::Io).store());
        let io = Arc::new(Mutex::new(StoreIo::new("mem", cs)));
        let store = DictMetadataStore::load_from_root(Arc::clone(&io), &root).unwrap();
        mem.fail_reads(true);
        store.increment_refcount(&k);
        mem.fail_reads(false);
        assert!(mem.fired(storage::mem_shared::Switch::FailReads) > 0, "the failed pack read was the cause");
        for i in 0..3 {
            if let Ok(r) = store.commit() {
                let saved = DictMetadataStore::load_from_root(Arc::clone(&io), &r).unwrap().get_refcount(&k);
                panic!("commit {i} after the dropped change saved the count {saved}");
            }
        }
        assert_eq!(store.get_refcount(&k), 1, "the dropped change is not in the store");
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_inode_count_after_reload() {
        let (_dir, store) = make_store();
        // Create 2 inodes
        store.create_inode(&new_file_meta()).unwrap();
        store.create_inode(&new_file_meta()).unwrap();
        let count_before = store.inode_count();
        assert_eq!(count_before, 3, "should have 3 inodes (root + 2)");

        // Commit and reload
        let root = store.commit().unwrap();
        let io = Arc::clone(store.io());
        let reloaded = DictMetadataStore::load_from_root(io, &root).unwrap();

        assert_eq!(reloaded.inode_count(), count_before,
            "inode_count should match original after load_from_root round-trip");
    }
    /// The walk gives the root record, the pages of each manifest list, the
    /// spilled xattr values and the content keys, each in its own kind of
    /// `Ref`.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn the_walk_gives_the_pages_and_the_keys_of_the_lists() {
        let (_dir, store) = make_store();
        let r = store.root_ino();
        for i in 0..40u32 {
            let ino = store.create_inode(&new_file_meta()).unwrap();
            store.link(r, &format!("f{i}"), ino).unwrap();
            let parts: Vec<_> = (0..(i % 7)).map(|j| ObjectKey::example(1000 + i * 10 + j)).collect();
            crate::testkit::set_raw_manifest(&store, ino, &parts).unwrap();
            if i % 3 == 0 {
                store.set_xattr(ino, "user.a", b"x").unwrap();
            }
            if i % 5 == 0 {
                // A spilled value: a file value of the xattr tree.
                store.set_xattr(ino, "user.big", &vec![i as u8; 3000]).unwrap();
            }
            for p in &parts {
                store.increment_refcount(p);
            }
        }
        let root = store.commit().unwrap();
        let mut io = NodeReader(Arc::clone(store.io().lock().unwrap().store()));
        let bytes = io.get_object(&root).unwrap();
        let at = |o: usize| parse_key(&bytes[o..o + KEY_BYTES]);
        let mut want = Vec::new();
        // The manifest lists: the values of the manifest tree, in key order
        // (each list is one page).
        let mut want_pages = vec![root];
        let mut want_content = Vec::new();
        let tree = crate::store_io::to_id(&at(root_rec::MANIFEST_DATA));
        let cs = Arc::clone(&io.0);
        for e in prolly::iter(&cs, &tree).unwrap() {
            let m = parse_key(&e.unwrap().1);
            want_pages.push(m);
            want_content.extend(load_manifest(&mut io, &m).unwrap());
        }
        // Then the spilled xattr values, in key order.
        let xattr_tree = crate::store_io::to_id(&at(root_rec::XATTR_DATA));
        let mut spilled = 0;
        for e in prolly::iter(&cs, &xattr_tree).unwrap() {
            if let XattrValue::Spilled(k) = <XattrValue as crate::pmap::TreeValue>::decode(&e.unwrap().1).unwrap() {
                want.push(k);
                spilled += 1;
            }
        }
        assert_eq!(spilled, 8, "one per fifth file");
        let (nodes, content) = referenced(&mut io, &root).unwrap();
        assert_eq!(nodes, want);
        assert_eq!(content, want_content);
        assert!(want_content.len() > 100 / KEY_BYTES, "many keys");
        // The tree nodes and the pages come apart from the file values.
        let (mut trees, mut pages, mut all) = (Vec::new(), Vec::new(), Vec::new());
        for_each_referenced(&mut io, &root, &mut |r, k| {
            match r {
                Ref::Tree => trees.push(k),
                Ref::Object => pages.push(k),
                Ref::Node | Ref::Content => return Ok(()),
            }
            all.push(k);
            Ok(())
        }).unwrap();
        assert_eq!(pages.len(), want_pages.len());
        assert!(want_pages.iter().all(|p| pages.contains(p)), "the root record and each list");
        assert_eq!(all, tree_nodes(&mut io, &root).unwrap());
        assert_eq!(all[0], root, "the root record first");
        assert_eq!(all[1], at(root_rec::MANIFEST_DATA), "then the manifest tree root");
        // The refcount tree root is a tree node, not a file value.
        let refcounts = at(root_rec::REFCOUNTS);
        assert!(prolly::count(&prolly::Ctx::uncached(&cs), &crate::store_io::to_id(&refcounts)).unwrap() > 100);
        assert!(trees.contains(&refcounts), "the refcount tree is in the tree nodes");
        assert!(!nodes.contains(&refcounts), "and not a file value");
        // The xattr tree root too, after the refcount tree nodes.
        let xattrs = at(root_rec::XATTR_DATA);
        let xi = trees.iter().position(|k| *k == xattrs).expect("the xattr tree is in the tree nodes");
        assert!(trees.iter().position(|k| *k == refcounts).unwrap() < xi, "manifest, refcounts, then xattrs");
        assert!(!nodes.contains(&xattrs));
        // Then the inode tree: its nodes are tree nodes, its records inline.
        let inodes = at(root_rec::INODE_DATA);
        assert_eq!(prolly::count(&prolly::Ctx::uncached(&cs), &crate::store_io::to_id(&inodes)).unwrap(), 41);
        let ii = trees.iter().position(|k| *k == inodes).expect("the inode tree is in the tree nodes");
        assert!(xi < ii, "manifest, refcounts, xattrs, then inodes");
        assert!(!nodes.contains(&inodes), "and not a file value");
        // The directory tree last (`.`, `..` and 40 names of the root).
        let dirs = at(root_rec::DIR_DATA);
        assert_eq!(prolly::count(&prolly::Ctx::uncached(&cs), &crate::store_io::to_id(&dirs)).unwrap(), 42);
        let di = trees.iter().position(|k| *k == dirs).expect("the directory tree is in the tree nodes");
        assert!(ii < di, "inodes, then directories");
        assert!(!nodes.contains(&dirs), "and not a file value");
        assert!(dir_leaf(&[0; 8], &[0; 9]).is_err(), "no name");
        assert!(dir_leaf(&[0; 9], &[0; 8]).is_err(), "short value");
        dir_leaf(&[0; 9], &[0; 9]).unwrap();
        // A bad xattr leaf entry is corrupt.
        assert!(xattr_leaf(&[1, 2, 3], &[0]).is_err(), "short key");
        assert!(xattr_leaf(&[0; 9], &[2]).is_err(), "bad tag");
        assert_eq!(xattr_leaf(&[0; 9], &[0, 1]).unwrap(), None);

        // A value that is not a page of a manifest list is refused.
        let short = crate::store_io::put_value(io.chunk_store(), &[1, 2, 3]).unwrap();
        assert!(crate::manifest_pages::for_each_page_key(io.chunk_store(), &short, &mut |_| Ok(())).is_err());
    }

    /// A manifest read answers from the overlay while the change is dirty,
    /// from the tree after a flush and after a commit, and a delete hides
    /// the manifest at each of these steps.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn manifest_read_sees_the_overlay_then_the_tree() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let files: Vec<u64> = (0..TREE_FLUSH as u32 + 3).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        let empty = store.manifest.root();
        // Dirty: below the flush limit, the tree is still empty.
        for (i, f) in files.iter().take(TREE_FLUSH - 1).enumerate() {
            crate::testkit::set_raw_manifest(&store, *f, &[ObjectKey::example(i as u32)]).unwrap();
        }
        assert_eq!(store.manifest.root(), empty);
        assert_eq!(store.get_manifest(files[0]).unwrap(), vec![ObjectKey::example(0)]);
        // The next write reaches the limit: a flush moves the entries to the tree.
        for (i, f) in files.iter().enumerate().skip(TREE_FLUSH - 1) {
            crate::testkit::set_raw_manifest(&store, *f, &[ObjectKey::example(i as u32)]).unwrap();
        }
        assert_ne!(store.manifest.root(), empty);
        assert!(store.manifest.dirty() < TREE_FLUSH);
        assert_eq!(store.get_manifest(files[0]).unwrap(), vec![ObjectKey::example(0)], "from the tree");
        let root = store.commit().unwrap();
        assert_eq!(store.manifest.dirty(), 0);
        for (i, f) in files.iter().enumerate() {
            assert_eq!(store.get_manifest(*f).unwrap(), vec![ObjectKey::example(i as u32)]);
            assert_eq!(store.manifest_digest(*f), store.manifest.read(&store.trees, f).unwrap());
        }
        // A delete: hidden while dirty, and after the commit.
        store.delete_inode(files[1]).unwrap();
        assert!(store.get_manifest(files[1]).is_err());
        assert_eq!(store.manifest_digest(files[1]), None);
        let root2 = store.commit().unwrap();
        assert!(store.get_manifest(files[1]).is_err());
        let old = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(old.get_manifest(files[1]).unwrap(), vec![ObjectKey::example(1)], "the old root keeps it");
        let new = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root2).unwrap();
        assert!(new.get_manifest(files[1]).is_err());
        assert_eq!(new.get_manifest(files[2]).unwrap(), vec![ObjectKey::example(2)]);
    }

    /// While a commit is prepared (between `begin_commit` and the install),
    /// writes past the flush limit do not move the working root; the
    /// commit holds the state at its cut and the later writes go to the
    /// next commit.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_flush_does_not_run_while_a_commit_is_prepared() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let files: Vec<u64> = (0..3 * TREE_FLUSH).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        crate::testkit::set_raw_manifest(&store, files[0], &[ObjectKey::example(1)]).unwrap();
        let p = store.begin_commit().unwrap();
        let at_cut = store.manifest.root();
        for f in &files[1..] {
            crate::testkit::set_raw_manifest(&store, *f, &[ObjectKey::example(2)]).unwrap();
        }
        assert_eq!(store.manifest.root(), at_cut, "no flush while prepared");
        assert_eq!(store.manifest.dirty(), files.len() - 1);
        let root = store.finish_commit(p).unwrap();
        let cut = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(cut.get_manifest(files[0]).unwrap(), vec![ObjectKey::example(1)]);
        assert!(cut.get_manifest(files[1]).is_err(), "a write after the cut is not in the root");
        // After the install, flushes run again.
        crate::testkit::set_raw_manifest(&store, files[1], &[ObjectKey::example(3)]).unwrap();
        assert!(store.manifest.dirty() < TREE_FLUSH);
        assert_eq!(store.get_manifest(files[1]).unwrap(), vec![ObjectKey::example(3)]);
        // A dropped (unfinished) commit requeues and ends the prepared state.
        crate::testkit::set_raw_manifest(&store, files[2], &[ObjectKey::example(4)]).unwrap();
        drop(store.begin_commit().unwrap());
        let root = store.commit().unwrap();
        let again = DictMetadataStore::load_from_root(Arc::clone(store.io()), &root).unwrap();
        assert_eq!(again.get_manifest(files[2]).unwrap(), vec![ObjectKey::example(4)]);
        assert_eq!(again.get_manifest(files[1]).unwrap(), vec![ObjectKey::example(3)]);
    }

    /// The manifest key of file `ino` at version `v` (the tests set these).
    fn mkey(ino: u64, v: u32) -> ObjectKey {
        ObjectKey::example(ino as u32 * 1000 + v)
    }

    /// `n` files linked under the root as `f<ino>`, each with its manifest at version 0.
    fn files_with_manifests(store: &DictMetadataStore, n: usize) -> Vec<u64> {
        (0..n)
            .map(|_| {
                let ino = store.create_inode(&new_file_meta()).unwrap();
                store.link(1, &format!("f{ino}"), ino).unwrap();
                crate::testkit::set_raw_manifest(store, ino, &[mkey(ino, 0)]).unwrap();
                ino
            })
            .collect()
    }

    /// A store of the root `root` in the same chunk store as `store`.
    fn reload(store: &DictMetadataStore, root: &ObjectKey) -> DictMetadataStore {
        DictMetadataStore::load_from_root(Arc::clone(store.io()), root).unwrap()
    }

    // A commit that fails before its roots are installed (at AfterApply and
    // at BeforeSync) leaves every change dirty again: the manifest tree
    // overlay, the inodes and the directories. The next commit writes them.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_failed_commit_before_install_requeues_every_overlay() {
        for fault in [CommitFault::AfterApply, CommitFault::BeforeSync] {
            let mem = Arc::new(storage::mem_shared::MemShared::new());
            let (_io, store) = mem_store(&mem);
            let files = files_with_manifests(&store, 12);
            store.commit().unwrap();
            // Changes of every kind: a manifest, a delete, a create, an inode.
            for f in &files[..5] {
                crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
            }
            store.unlink(1, &format!("f{}", files[11])).unwrap();
            store.delete_inode(files[11]).unwrap();
            let new = store.create_inode(&new_file_meta()).unwrap();
            store.link(1, "new", new).unwrap();
            crate::testkit::set_raw_manifest(&store, new, &[mkey(new, 1)]).unwrap();
            store.modify_inode(files[7], |m| m.size = 77).unwrap();
            let (rc_a, rc_b) = (mkey(1, 9), mkey(2, 9));
            store.increment_refcount(&rc_a);
            store.increment_refcount(&rc_a);
            store.increment_refcount(&rc_b);
            // An inline and a spilled xattr.
            store.set_xattr(files[3], "user.small", b"inline").unwrap();
            store.set_xattr(files[4], "user.big", &vec![9u8; 3000]).unwrap();

            store.test_fail_next_commit_at(fault);
            assert!(store.commit().is_err(), "{fault:?}");
            assert!(store.has_uncommitted_changes(), "{fault:?}");
            assert!(store.manifest.dirty() > 0, "{fault:?}: the manifest overlay is dirty again");
            assert!(store.refcounts.dirty() > 0, "{fault:?}: the refcount overlay is dirty again");
            assert!(store.xattrs.dirty() > 0, "{fault:?}: the xattr overlay is dirty again");
            assert!(store.inodes.dirty() > 0, "{fault:?}: the inode overlay is dirty again");
            assert!(store.dirs.dirty() > 0, "{fault:?}: the directory overlay is dirty again");
            assert!(!store.prepared.load(Ordering::Relaxed), "{fault:?}: flushes may run again");
            // The state is still readable.
            assert_eq!(store.get_manifest(files[0]).unwrap(), vec![mkey(files[0], 1)]);

            let root = store.commit().unwrap();
            assert_eq!(store.manifest.dirty(), 0, "{fault:?}");
            let re = reload(&store, &root);
            for f in &files[..5] {
                assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 1)], "{fault:?}");
            }
            for f in &files[5..11] {
                assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 0)], "{fault:?}");
            }
            assert!(re.get_manifest(files[11]).is_err(), "{fault:?}: deleted");
            assert!(re.get_inode(files[11]).is_err(), "{fault:?}: deleted");
            assert!(re.lookup(1, &format!("f{}", files[11])).is_err(), "{fault:?}");
            assert_eq!(re.lookup(1, "new").unwrap(), new, "{fault:?}");
            assert_eq!(re.get_manifest(new).unwrap(), vec![mkey(new, 1)], "{fault:?}");
            assert_eq!(re.get_inode(files[7]).unwrap().size, 77, "{fault:?}");
            assert_eq!((re.get_refcount(&rc_a), re.get_refcount(&rc_b)), (2, 1), "{fault:?}");
            assert_eq!(re.get_xattr(files[3], "user.small").unwrap(), b"inline", "{fault:?}");
            assert_eq!(re.get_xattr(files[4], "user.big").unwrap(), vec![9u8; 3000], "{fault:?}");
        }
    }

    // A commit that fails after its roots are installed (AfterInstall, and
    // BeforePreRootSync after the sync) loses nothing: the edits are in the
    // working roots, and the next commit writes the root again.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_failed_commit_after_install_keeps_the_state() {
        for fault in [CommitFault::AfterInstall, CommitFault::BeforePreRootSync, CommitFault::BeforeRoot] {
            let mem = Arc::new(storage::mem_shared::MemShared::new());
            let (_io, store) = mem_store(&mem);
            let files = files_with_manifests(&store, 12);
            store.commit().unwrap();
            for f in &files[..5] {
                crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
            }
            store.unlink(1, &format!("f{}", files[11])).unwrap();
            store.delete_inode(files[11]).unwrap();
            let new = store.create_inode(&new_file_meta()).unwrap();
            store.link(1, "new", new).unwrap();
            store.modify_inode(files[7], |m| m.size = 77).unwrap();
            let (rc_a, rc_b) = (mkey(1, 9), mkey(2, 9));
            store.increment_refcount(&rc_a);
            store.increment_refcount(&rc_a);
            store.increment_refcount(&rc_b);
            store.set_xattr(files[3], "user.small", b"inline").unwrap();
            store.set_xattr(files[4], "user.big", &vec![9u8; 3000]).unwrap();

            store.test_fail_next_commit_at(fault);
            assert!(store.commit().is_err(), "{fault:?}");
            assert!(store.has_uncommitted_changes(), "{fault:?}: no root was logged");
            assert!(!store.prepared.load(Ordering::Relaxed), "{fault:?}");
            assert_eq!(store.manifest.dirty(), 0, "{fault:?}: the edits are in the tree");
            assert_eq!(store.refcounts.dirty(), 0, "{fault:?}: the counts are in the tree");
            assert_eq!(store.xattrs.dirty(), 0, "{fault:?}: the xattrs are in the tree");
            assert_eq!(store.inodes.dirty(), 0, "{fault:?}: the inodes are in the tree");
            assert_eq!(store.dirs.dirty(), 0, "{fault:?}: the entries are in the tree");
            assert_eq!(store.get_manifest(files[0]).unwrap(), vec![mkey(files[0], 1)], "{fault:?}");
            assert!(store.get_manifest(files[11]).is_err(), "{fault:?}");

            let root = store.commit().unwrap();
            let re = reload(&store, &root);
            for f in &files[..5] {
                assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 1)], "{fault:?}");
            }
            for f in &files[5..11] {
                assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 0)], "{fault:?}");
            }
            assert!(re.get_manifest(files[11]).is_err(), "{fault:?}");
            assert_eq!(re.lookup(1, "new").unwrap(), new, "{fault:?}");
            assert_eq!(re.get_inode(files[7]).unwrap().size, 77, "{fault:?}");
            assert_eq!((re.get_refcount(&rc_a), re.get_refcount(&rc_b)), (2, 1), "{fault:?}");
            assert_eq!(re.get_xattr(files[3], "user.small").unwrap(), b"inline", "{fault:?}");
            assert_eq!(re.get_xattr(files[4], "user.big").unwrap(), vec![9u8; 3000], "{fault:?}");
        }
    }

    // PMAP-03: writers set manifests (flushes run at TREE_FLUSH = 8) while a
    // commit thread commits in a loop. Each writer reads back what it just
    // wrote (never an older value, also in the window of a flush or commit
    // install); at the end every inode has its last version, before and
    // after a final commit and a reload.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_manifest_set_racing_flushes_and_commits_loses_nothing() {
        const THREADS: usize = 4;
        const PER: usize = 64;
        const VERSIONS: u32 = 40;
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let inos: Vec<u64> = (0..THREADS * PER).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        let writers_left = std::sync::atomic::AtomicUsize::new(THREADS);
        let commits = AtomicU64::new(0);
        std::thread::scope(|s| {
            let (store, writers_left, commits) = (&store, &writers_left, &commits);
            for mine in inos.chunks(PER) {
                s.spawn(move || {
                    // Counts the thread out also on a panic, so the commit thread ends.
                    struct Done<'a>(&'a std::sync::atomic::AtomicUsize);
                    impl Drop for Done<'_> {
                        fn drop(&mut self) {
                            self.0.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                    let _done = Done(writers_left);
                    for v in 1..=VERSIONS {
                        for ino in mine {
                            crate::testkit::set_raw_manifest(store, *ino, &[mkey(*ino, v)]).unwrap();
                            let got = store.get_manifest(*ino).unwrap();
                            assert_eq!(got, vec![mkey(*ino, v)], "inode {ino} read back an older version than {v}");
                        }
                    }
                });
            }
            s.spawn(move || {
                while writers_left.load(Ordering::SeqCst) > 0 {
                    store.commit().unwrap();
                    commits.fetch_add(1, Ordering::Relaxed);
                }
            });
        });
        assert!(commits.load(Ordering::Relaxed) > 0, "commits ran during the writes");
        let check = |s: &DictMetadataStore, what: &str| {
            for ino in &inos {
                assert_eq!(s.get_manifest(*ino).unwrap(), vec![mkey(*ino, VERSIONS)], "{what}: inode {ino}");
            }
        };
        check(&store, "before the final commit");
        let root = store.commit().unwrap();
        check(&store, "after the final commit");
        check(&reload(&store, &root), "after a reload");
    }

    // RESEARCH Pitfall 1: a read in the window of a flush (the new root is
    // installed, the overlay is not settled yet) sees the flushed value.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_read_in_the_flush_window_sees_the_new_value() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let store = Arc::new(store);
        let files: Vec<u64> = (0..TREE_FLUSH).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        let empty = store.manifest.root();
        type Seen = Vec<(bool, Vec<Option<ObjectKey>>)>;
        let seen: Arc<Mutex<Seen>> = Arc::default();
        {
            let (weak, seen, files) = (Arc::downgrade(&store), Arc::clone(&seen), files.clone());
            store.test_set_flush_hook(move || {
                let st = weak.upgrade().unwrap();
                let moved = st.manifest.root() != empty;
                let values = files.iter().map(|f| st.manifest.read(&st.trees, f).unwrap()).collect();
                seen.lock().unwrap().push((moved, values));
            });
        }
        // The last write reaches TREE_FLUSH and flushes.
        for f in &files {
            crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
        }
        store.test_clear_flush_hook();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "one flush ran");
        let (moved, values) = &seen[0];
        assert!(*moved, "the hook ran after the install of the new root");
        // Every key reads the flushed value in the window, not an older one
        // and not a miss.
        for (f, v) in files.iter().zip(values) {
            assert_eq!(*v, Some(store.test_prepare_raw_manifest(&[mkey(*f, 1)])), "key {f}");
        }
        assert_eq!(store.manifest.dirty(), 0);
    }

    // RESEARCH Pitfall 2: a change after the cut is not in the root of that
    // commit, also when writes pass the flush limit before the root is
    // installed, and it is in the next root.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_post_cut_change_is_not_in_the_committed_root() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let before = files_with_manifests(&store, 10);
        let after: Vec<u64> = (0..20).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        let p = store.begin_commit().unwrap();
        for f in &after {
            crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
        }
        crate::testkit::set_raw_manifest(&store, before[0], &[mkey(before[0], 9)]).unwrap();
        assert!(after.len() > TREE_FLUSH);
        let root = store.finish_commit(p).unwrap();
        let cut = reload(&store, &root);
        for f in &after {
            assert!(cut.get_manifest(*f).is_err(), "inode {f}: a write after the cut is not in the root");
        }
        assert_eq!(cut.get_manifest(before[0]).unwrap(), vec![mkey(before[0], 0)]);
        for f in &after {
            assert_eq!(store.get_manifest(*f).unwrap(), vec![mkey(*f, 1)], "the live store has it");
        }
        let next = store.commit().unwrap();
        let re = reload(&store, &next);
        for f in &after {
            assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 1)], "the next root has it");
        }
        assert_eq!(re.get_manifest(before[0]).unwrap(), vec![mkey(before[0], 9)]);
    }

    // The same, with the writes made while the commit runs on another
    // thread (anywhere between its cut and its end): the root never has a
    // write that came after the cut. `cut_done` is sent after the cut.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn writes_during_the_finish_are_not_in_the_committed_root() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let base = files_with_manifests(&store, 10);
        for round in 1..=10u32 {
            let late: Vec<u64> = (0..3 * TREE_FLUSH).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
            let (cut_done, cut_rx) = std::sync::mpsc::channel();
            let root = std::thread::scope(|s| {
                let store = &store;
                let committer = s.spawn(move || {
                    let p = store.begin_commit().unwrap();
                    cut_done.send(()).unwrap();
                    store.finish_commit(p).unwrap()
                });
                cut_rx.recv_timeout(LIMIT).unwrap();
                for f in &late {
                    crate::testkit::set_raw_manifest(store, *f, &[mkey(*f, round)]).unwrap();
                }
                committer.join().unwrap()
            });
            let cut = reload(&store, &root);
            for f in &late {
                assert!(cut.get_manifest(*f).is_err(), "round {round}: inode {f} is not in the root of the cut");
            }
            for f in &base {
                assert_eq!(cut.get_manifest(*f).unwrap(), vec![mkey(*f, 0)]);
            }
            let next = store.commit().unwrap();
            let re = reload(&store, &next);
            for f in &late {
                assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, round)], "round {round}");
            }
        }
    }

    // A flush that fails requeues its entries (they stay readable) and keeps
    // the error: the next commit fails with it, and the commit after that
    // writes every change.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support getgid (DictMetadataStore::new)")]
    fn a_failed_flush_requeues_and_fails_the_next_commit() {
        let mem = Arc::new(storage::mem_shared::MemShared::new());
        let (_io, store) = mem_store(&mem);
        let files: Vec<u64> = (0..2 * TREE_FLUSH).map(|_| store.create_inode(&new_file_meta()).unwrap()).collect();
        let empty = store.manifest.root();
        store.test_fail_next_flush();
        // The write that reaches TREE_FLUSH flushes, and the flush fails.
        for f in &files[..TREE_FLUSH] {
            crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
        }
        assert_eq!(store.manifest.root(), empty, "the failed flush installed nothing");
        assert_eq!(store.manifest.dirty(), TREE_FLUSH, "the entries are dirty again");
        for f in &files[..TREE_FLUSH] {
            assert_eq!(store.get_manifest(*f).unwrap(), vec![mkey(*f, 1)], "still readable");
        }
        // The next write flushes again (the fault is used up).
        for f in &files[TREE_FLUSH..] {
            crate::testkit::set_raw_manifest(&store, *f, &[mkey(*f, 1)]).unwrap();
        }
        assert_ne!(store.manifest.root(), empty);
        let e = store.commit().unwrap_err();
        assert!(e.to_string().contains("injected flush fault"), "{e}");
        let root = store.commit().unwrap();
        let re = reload(&store, &root);
        for f in &files {
            assert_eq!(re.get_manifest(*f).unwrap(), vec![mkey(*f, 1)]);
        }
    }
}
