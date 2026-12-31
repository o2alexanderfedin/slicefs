//! `StoreIo`: the metadata nodes (inodes, directory lists, maps, manifests,
//! root records) in the chunk store, next to the file content.
//!
//! A value (`put_value`) is stored like a file: FastCDC chunks under a
//! manifest tree (`chunk_store::file`). The key is the `ObjectId` of the
//! manifest root, as a `ObjectKey`. The root record, the commit and the pages
//! of a manifest list are not values: each is one engine object of its own
//! kind (`put_object`), so the engine reads its links from its bytes.
//!
//! The metadata and the file content share one `ChunkStore`: a commit syncs
//! it (every earlier put goes into a durable pack), then commits the head to
//! the branch of the mount.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkStore, ObjectId};
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetaError;

/// Read nodes by key.
pub trait NodeRead {
    /// The bytes of the node `key`, or `None` if it is missing or damaged.
    fn get_node(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>>;

    /// The bytes of the one object `key` (a root record, a commit or a page
    /// of a manifest list: see [`put_object`]).
    fn get_object(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
        get_object(self.chunk_store(), key)
    }

    /// The chunk store of the nodes (for reads of a node in windows).
    fn chunk_store(&self) -> &ChunkStore;
}

/// Store nodes.
pub trait NodeWrite: NodeRead {
    /// Store `bytes` as one node and return its key. An error is kept and
    /// returned by the next sync (so a commit never logs a root over it).
    fn put_node(&mut self, bytes: &[u8]) -> ObjectKey;

    /// Run `put` on the chunk store as one put, with the error rule of
    /// [`put_node`](Self::put_node): an error is kept and the key is
    /// `ObjectKey::ZERO`.
    fn put_with(&mut self, put: &mut dyn FnMut(&ChunkStore) -> chunk_store::Result<ObjectKey>) -> ObjectKey;

    /// Store `bytes` as the one object of `kind` (see [`put_object`]).
    fn put_kind(&mut self, kind: u8, bytes: &[u8]) -> ObjectKey {
        self.put_with(&mut |cs| put_object(cs, kind, bytes))
    }
}

impl<T: NodeRead + ?Sized> NodeRead for &mut T {
    fn get_node(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
        (**self).get_node(key)
    }

    fn chunk_store(&self) -> &ChunkStore {
        (**self).chunk_store()
    }
}

impl<T: NodeWrite + ?Sized> NodeWrite for &mut T {
    fn put_node(&mut self, bytes: &[u8]) -> ObjectKey {
        (**self).put_node(bytes)
    }

    fn put_with(&mut self, put: &mut dyn FnMut(&ChunkStore) -> chunk_store::Result<ObjectKey>) -> ObjectKey {
        (**self).put_with(put)
    }
}

// An `ObjectKey` holds the bytes of an `ObjectId` (tag + digest).
const _: () = assert!(chunk_store::ID_LEN == slicefs_traits::key::KEY_BYTES);
const _: () = assert!(chunk_store::DIGEST_LEN == slicefs_traits::key::DIGEST_BYTES);

/// `ObjectId` as the `ObjectKey` that the metadata stores (the same bytes).
pub fn to_key(id: ObjectId) -> ObjectKey {
    ObjectKey(id.0)
}

/// The `ObjectId` of a key from the metadata.
pub fn to_id(k: &ObjectKey) -> ObjectId {
    ObjectId(k.0)
}

/// Store `bytes` as one value (a file or a node) and return its key.
pub fn put_value(cs: &ChunkStore, bytes: &[u8]) -> chunk_store::Result<ObjectKey> {
    let mut w = FileWriter::default();
    w.write(cs, bytes)?;
    w.finish(cs).map(to_key)
}

/// All bytes of the value `key`. The error says why not (#65): `Missing`,
/// `Corrupt`, `UnknownHash` or `Io`.
pub fn get_value(cs: &ChunkStore, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
    let mut r = FileReader::open(cs, to_id(key))?;
    let n = r.len() as usize;
    r.read(cs, 0, n)
}

/// Store `bytes` as one engine object of `kind` and return its key. The engine
/// records the links of the object (`SliceRefs`), and each link must be in the
/// store already. The bytes are not cut: the object is at most
/// `Tuning::max_object`.
pub fn put_object(cs: &ChunkStore, kind: u8, bytes: &[u8]) -> chunk_store::Result<ObjectKey> {
    cs.put_kind(kind, bytes).map(to_key)
}

/// The bytes of the one object `key` (written by [`put_object`]).
pub fn get_object(cs: &ChunkStore, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
    cs.read(&to_id(key))
}

/// The one mapping of a store error to a [`MetaError`] at the metadata
/// boundary (owner answer Q1 of Phase 71). A busy store error
/// ([`chunk_store::is_store_busy`]) becomes [`MetaError::Busy`], with the
/// stall limit of a stall exit ([`chunk_store::store_busy_limit`]) and the
/// error as its source (inside `io::Error::other`, where `is_store_busy`
/// still finds it). Any other error gets the old mapping of the site:
/// `other(e)`, with the same value.
///
/// Give it the value that `is_store_busy` knows: a `chunk_store::Error`, or
/// an `io::Error` that wraps one. The bare inner `io::Error` of
/// `chunk_store::Error::Io` and a whole `prolly::Error` are never busy for
/// it.
pub fn busy_or<E>(e: E, other: impl FnOnce(E) -> MetaError) -> MetaError
where
    E: std::error::Error + Send + Sync + 'static,
{
    if chunk_store::is_store_busy(&e) {
        let stall = chunk_store::store_busy_limit(&e);
        return MetaError::busy(stall, Some(io::Error::other(e)));
    }
    other(e)
}

/// The metadata error for a node `what` that could not be read: an I/O error
/// stays an I/O error; a missing, damaged or unknown-hash node is corrupt
/// metadata (every node that a root refers to must be there).
pub fn node_err(what: &str, key: &ObjectKey, e: chunk_store::Error) -> MetaError {
    // `busy_or` gets the whole store error: the inner `io::Error` of
    // `Error::Io` is not busy for `is_store_busy`.
    busy_or(e, |e| match e {
        chunk_store::Error::Io(io) => MetaError::Io(io),
        e => MetaError::Corrupted(format!("{what} {key:?}: {e}")),
    })
}

/// Read-only node access on a shared chunk store, without the `StoreIo`
/// lock (for the GC mark and for readers in other threads).
#[derive(Clone)]
pub struct NodeReader(pub Arc<ChunkStore>);

impl NodeRead for NodeReader {
    fn get_node(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
        get_value(&self.0, key)
    }

    fn chunk_store(&self) -> &ChunkStore {
        &self.0
    }
}

/// Node writes on a shared chunk store, without the `StoreIo` lock (for a
/// commit that runs beside requests, #108). Keeps the first put error.
pub struct NodeWriter {
    cs: Arc<ChunkStore>,
    failed: Option<io::Error>,
    puts: u64,
}

impl NodeWriter {
    pub fn new(cs: Arc<ChunkStore>) -> Self {
        Self { cs, failed: None, puts: 0 }
    }

    /// Number of nodes put so far.
    pub fn puts(&self) -> u64 {
        self.puts
    }

    /// The first put error, if any.
    pub fn result(&mut self) -> io::Result<()> {
        self.failed.take().map_or(Ok(()), Err)
    }
}

impl NodeRead for NodeWriter {
    fn get_node(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
        get_value(&self.cs, key)
    }

    fn chunk_store(&self) -> &ChunkStore {
        &self.cs
    }
}

impl NodeWrite for NodeWriter {
    fn put_node(&mut self, bytes: &[u8]) -> ObjectKey {
        self.put_with(&mut |cs| put_value(cs, bytes))
    }

    fn put_with(&mut self, put: &mut dyn FnMut(&ChunkStore) -> chunk_store::Result<ObjectKey>) -> ObjectKey {
        self.puts += 1;
        match put(&self.cs) {
            Ok(k) => k,
            Err(e) => {
                if self.failed.is_none() {
                    self.failed = Some(io::Error::other(e));
                }
                ObjectKey::ZERO
            }
        }
    }
}

/// The node store of a mounted (or opened) store directory.
pub struct StoreIo {
    root: PathBuf,
    cs: Arc<ChunkStore>,
    /// The first put error since the last sync.
    failed: Option<io::Error>,
    /// Nodes put since the last `sync_written`.
    unsynced: usize,
    /// Number of `sync_written` calls that had something to sync (for tests).
    syncs: u64,
    /// The node cache of the metadata trees (fixed byte cap).
    node_cache: Arc<prolly::NodeCache>,
    /// The config of the metadata trees.
    tree_config: prolly::Config,
}

/// Byte cap of the node cache of a `StoreIo` (26-CONTEXT.md "Node cache size").
pub const NODE_CACHE_BYTES: usize = 64 << 20;

impl StoreIo {
    /// Nodes of the store directory `root`, in `cs` (the chunk store of that
    /// directory, shared with the file content).
    pub fn new(root: impl Into<PathBuf>, cs: Arc<ChunkStore>) -> Self {
        Self {
            root: root.into(),
            cs,
            failed: None,
            unsynced: 0,
            syncs: 0,
            node_cache: Arc::new(prolly::NodeCache::new(NODE_CACHE_BYTES)),
            tree_config: prolly::Config::DEFAULT,
        }
    }

    /// Open the chunk store of `root` (the engine spaces below `root`) for a `StoreIo`
    /// that is the only user of that directory (tests, tools).
    pub fn open(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        let cs = ChunkStore::open(&root, crate::refs::options()).map_err(io::Error::other)?;
        Ok(Self::new(root, Arc::new(cs)))
    }

    /// Open the front of `root` on the branch `main`, with its journal in
    /// `local/` of `root`, for a test or a tool that writes a store with a
    /// write log (`create_wal` takes the journal that this gives). A commit
    /// of the metadata store goes to this branch.
    pub fn open_on_branch(root: impl Into<PathBuf>) -> io::Result<(Self, Arc<storage_engine::BranchLog>)> {
        Self::open_on(root, "main")
    }

    /// [`StoreIo::open_on_branch`] on the branch `branch`. Only tests call it
    /// (a mount opens its branch through `slicefs_cli::content`, with the node
    /// id of the header as the store id), so it uses a fixed store id.
    pub fn open_on(root: impl Into<PathBuf>, branch: &str) -> io::Result<(Self, Arc<storage_engine::BranchLog>)> {
        Self::open_on_with(root, branch, storage::FileSync::Full)
    }

    /// [`StoreIo::open_on`] with the sync `sync` of the store folder and of
    /// the journal. `FileSync::Skip` is only for a test whose store is in a
    /// temporary folder: then the real time of the test does not follow the
    /// sync time of the disk (#907). Every other opener of the same folder in
    /// the process must use the same sync (`dir_store_with`): a handle of
    /// another sync replaces the shared handle of the folder.
    pub fn open_on_with(root: impl Into<PathBuf>, branch: &str, sync: storage::FileSync) -> io::Result<(Self, Arc<storage_engine::BranchLog>)> {
        let root = root.into();
        let opts = crate::refs::options();
        let store = ChunkStore::prepare(chunk_store::engine::dir_store_with(&root, sync).map_err(io::Error::other)?, &opts).map_err(io::Error::other)?;
        // A fixed id of the store: this helper has no header. A lease of a dead
        // writer on this journal folder is then taken at once (liveness proof, row 1).
        let take = storage_engine::OpenOptions { store_id: Some(*b"slicefs-test-sto"), ..storage_engine::OpenOptions::default() };
        let home = storage_engine::DirHome::new(&root.join("local")).with_sync(sync);
        let (writer, log) = storage_engine::BranchLog::open_with(&store, branch, &home, &take)
            .map_err(|e| io::Error::other(chunk_store::engine::map_err(e)))?;
        let cs = ChunkStore::on_branch(store, writer, opts).map_err(io::Error::other)?;
        Ok((Self::new(root, Arc::new(cs)), Arc::new(log)))
    }

    /// The store directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The chunk store.
    pub fn store(&self) -> &Arc<ChunkStore> {
        &self.cs
    }

    /// The node cache of the metadata trees (shared by the stores loaded
    /// on this `StoreIo`).
    pub fn node_cache(&self) -> Arc<prolly::NodeCache> {
        Arc::clone(&self.node_cache)
    }

    /// The config of the metadata trees: the default rule with the
    /// boundary salt of the store (see [`StoreIo::with_tree_salt`]).
    pub fn tree_config(&self) -> prolly::Config {
        self.tree_config
    }

    /// Use the boundary salt of the store (`None`: no salt) for every tree
    /// this `StoreIo` writes. A salted store has salted cuts in every
    /// tree, so a tree is the same for the same entries. Call it before
    /// the store loads.
    #[must_use]
    pub fn with_tree_salt(mut self, salt: Option<[u8; 32]>) -> Self {
        self.tree_config = prolly::Config::DEFAULT.with_salt(salt);
        self
    }

    /// Set the byte cap of the node cache (`--meta-cache-size`): a new, empty
    /// cache replaces the old one. Call it before the store loads, because a
    /// store that is loaded already keeps the cache it was given.
    pub fn set_node_cache_bytes(&mut self, cap: usize) {
        self.node_cache = Arc::new(prolly::NodeCache::new(cap));
    }

    /// Nodes put since the last `sync_written`.
    pub fn unsynced_count(&self) -> usize {
        self.unsynced
    }

    /// Number of syncs that had nodes to sync.
    pub fn sync_count(&self) -> u64 {
        self.syncs
    }

    /// Make every node put since the last call durable (with all other
    /// objects of the chunk store). A commit calls this before it logs the
    /// root. Returns a put error kept since the last call.
    pub fn sync_written(&mut self) -> io::Result<()> {
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        if self.unsynced == 0 {
            return Ok(());
        }
        self.cs.sync().map_err(io::Error::other)?;
        self.unsynced = 0;
        self.syncs += 1;
        Ok(())
    }
}

impl StoreIo {
    /// For a commit that syncs the chunk store itself, with this lock
    /// released (#108): returns the put error kept since the last sync, else
    /// counts the sync the caller makes next (the unsynced count goes to 0).
    pub fn begin_commit_sync(&mut self) -> io::Result<()> {
        if let Some(e) = self.failed.take() {
            return Err(e);
        }
        self.unsynced = 0;
        self.syncs += 1;
        Ok(())
    }

    /// Keep `e` as the put error of this store, as a failed `put_node`
    /// does, when no error is kept yet. A test seam (as
    /// `DictMetadataStore::test_set_ref_verify_hook`).
    #[doc(hidden)]
    pub fn test_keep_put_error(&mut self, e: io::Error) {
        if self.failed.is_none() {
            self.failed = Some(e);
        }
    }
}

impl NodeRead for StoreIo {
    fn get_node(&mut self, key: &ObjectKey) -> chunk_store::Result<Vec<u8>> {
        get_value(&self.cs, key)
    }

    fn chunk_store(&self) -> &ChunkStore {
        &self.cs
    }
}

impl NodeWrite for StoreIo {
    fn put_node(&mut self, bytes: &[u8]) -> ObjectKey {
        self.put_with(&mut |cs| put_value(cs, bytes))
    }

    fn put_with(&mut self, put: &mut dyn FnMut(&ChunkStore) -> chunk_store::Result<ObjectKey>) -> ObjectKey {
        self.unsynced += 1;
        match put(&self.cs) {
            Ok(k) => k,
            Err(e) => {
                if self.failed.is_none() {
                    self.failed = Some(io::Error::other(e));
                }
                ObjectKey::ZERO
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_node_reads_back_and_equal_bytes_share_a_key() {
        let dir = TempDir::new().unwrap();
        let mut io = StoreIo::open(dir.path()).unwrap();
        let a = io.put_node(b"hello, SliceFS!");
        assert_eq!(io.get_node(&a).unwrap(), b"hello, SliceFS!");
        assert_eq!(io.put_node(b"hello, SliceFS!"), a);
        let empty = io.put_node(b"");
        assert_eq!(io.get_node(&empty).unwrap(), b"");
        assert_ne!(empty, a);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn a_missing_node_says_missing() {
        use chunk_store::ObjectHasher;
        let dir = TempDir::new().unwrap();
        let mut io = StoreIo::open(dir.path()).unwrap();
        let absent = to_key(chunk_store::Blake3_256.id(b"never stored"));
        assert!(matches!(io.get_node(&absent), Err(chunk_store::Error::Missing(_))));
        // A key with a tag this build does not know says so (#65).
        assert!(matches!(io.get_node(&ObjectKey::example(1)), Err(chunk_store::Error::UnknownHash(_))));
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn sync_written_syncs_only_after_puts() {
        let dir = TempDir::new().unwrap();
        let mut io = StoreIo::open(dir.path()).unwrap();
        io.sync_written().unwrap();
        assert_eq!(io.sync_count(), 0);
        io.put_node(b"x");
        assert_eq!(io.unsynced_count(), 1);
        io.sync_written().unwrap();
        assert_eq!((io.unsynced_count(), io.sync_count()), (0, 1));
        io.sync_written().unwrap();
        assert_eq!(io.sync_count(), 1);
    }

    /// An open of a `StoreIo` with its journal in a folder.
    type Open = dyn Fn(&Path) -> io::Result<(StoreIo, Arc<storage_engine::BranchLog>)>;

    /// The disk syncs on this thread of an open with `open`, a put, a sync
    /// of the written nodes and a close, in a new folder.
    fn syncs_of(open: &Open) -> u64 {
        let dir = TempDir::new().unwrap();
        let before = storage::syncs_on_this_thread();
        let (mut io, log) = open(dir.path()).unwrap();
        io.put_node(b"x");
        io.sync_written().unwrap();
        let cs = Arc::clone(io.store());
        drop((io, log));
        cs.close().unwrap();
        storage::syncs_on_this_thread() - before
    }

    /// #907: `open_on_with` with `FileSync::Skip` makes no disk sync, in the
    /// store folder and in the journal, so a test on it does not wait for the
    /// disk. `open_on` keeps the full sync.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn open_on_with_skip_makes_no_disk_sync() {
        assert_eq!(syncs_of(&|d| StoreIo::open_on_with(d, "main", storage::FileSync::Skip)), 0);
        assert!(syncs_of(&|d| StoreIo::open_on(d, "main")) > 0, "open_on makes the store durable");
    }
}
