//! The rehash engine: copy every live value of a store into a new store under
//! another hash and/or another chunk profile, and give the roots that refer to
//! the new keys (`slicefs rehash`). The source store is only read; the target
//! store is a different store (a store has one hash, so the values cannot be
//! written again into the store that holds them).
//!
//! Every file content and every metadata node is a value: bytes in FastCDC
//! chunks under a manifest tree (`chunk_store::file`). The engine has two
//! primitives:
//!
//! - **Byte copy of a value.** File content and the spilled xattr values
//!   hold no content address, so their bytes stay the same.
//!   They are streamed from a [`FileReader`] (every object read is
//!   verified, a read window of [`WINDOW`] bytes) into a [`FileWriter`] of
//!   the target store, which is open with the target hasher and its profile
//!   (the bytes are cut again with that profile).
//!   The new key is the key of a fresh write of the same bytes. The tree is
//!   not translated node by node: the manifest node cuts depend on the IDs
//!   (`is_cut`), so only the real writer gives the fresh-write key.
//! - **Translation of a key-carrying object.** The manifest lists (paged
//!   `K_MANIFEST_PAGE` objects) and the root record (one `K_ROOT` object) are
//!   read one page at a time; each key is replaced by its new key, and the
//!   object is written again with `put_kind`. They are always translated, also
//!   when their own key has the target tag: they can list keys of another tag.
//! - **Rebuild of a map tree** (the `manifest_data`, `refcounts`,
//!   `xattr_data`, `inode_data` and `dir_data` prolly trees). A tree
//!   node holds the IDs of its children, so every node ID changes with the
//!   hash. The old tree is read in key order with a cursor (one path of
//!   nodes, no cache; every object read is verified with the hasher of its
//!   tag), each value is translated (a manifest key through the manifest
//!   list translation; a spilled xattr value through the byte copy, an
//!   inline one copied; an inode record and a directory entry copied, they
//!   hold no key), and the entries go into a `prolly::Builder` of the
//!   target store with the store's boundary salt (`RehashOptions::tree_salt`).
//!   The manifest and inode keys (inode numbers) and the xattr and
//!   directory keys (inode number and name) do not change, so their order
//!   does not either. The refcount keys are content keys and do change: the rows
//!   are sorted by their new keys with the external sorter of the chunk
//!   store, and rows that get one new key are merged (saturating sum).
//!   A tree is always rebuilt, also when every node already has the target
//!   tag (the build then gives the same IDs): to know that its values need
//!   no translation, all of its leaves must be read anyway, and the rebuild
//!   costs only the puts of nodes that dedup drops. A dry run reads and
//!   translates the same way and writes no node.
//!
//! Every value is written to the target store, also one whose key already has
//! the target tag: the target store has none of them. The old-to-new map
//! ([`KeyMap`], on disk in the map directory) maps (node kind, old key) to the
//! new key, so a value that many inodes or roots share is done once. A miss
//! only costs a write with the same result (the target store drops a
//! duplicate). A copy that a crash stopped is made again from the start by the
//! same call: the objects that are in the target store already are hits.
//!
//! RAM does not grow with the object count: per value one read window, one
//! reader and one writer (one path of nested values at a time: root record,
//! manifest list, content), and one page for each level of a manifest list; per tree one path of the cursor and one
//! node per level of the builder; the map cache of
//! `map::CACHE_SLOTS * map::SLOT` bytes (about 1.1 MB); the fixed buffers
//! of the sorter (a 4 MiB sort chunk, 32 merge inputs of 64 KiB). No value
//! and no map is read into RAM whole (only the root record, which has a
//! fixed size). Disk: the map file (about 134 bytes per distinct key at
//! half load) and the sorted refcount rows of one root at a time.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chunk_store::extsort::{self, SortCfg, Sorter, TmpDir};
use chunk_store::file::{for_each_file_object, FileReader, FileWriter};
use chunk_store::{ChunkStore, ObjectHasher};
use slicefs_traits::key::{ObjectKey, KEY_BYTES};

use crate::store::root_rec;
use crate::store_io::{to_id, to_key};

pub mod map;
pub use map::{KeyMap, Kind};

/// Bytes read from a value at a time.
pub const WINDOW: usize = 1 << 20;

/// The tree roots of a store that a rehash rewrites: the tree of the head
/// commit first, then the tree of every other ref target. The roots are
/// distinct.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootSet {
    pub roots: Vec<ObjectKey>,
}

/// What a run does.
pub enum Mode {
    /// Write the new objects. `map_dir` holds the temp files of the run (a
    /// new directory each run; the caller removes it).
    Rewrite { map_dir: PathBuf },
    /// Write nothing in the store: read and verify what a real run reads,
    /// and count. `map_dir` holds the map file, as in a real run, so that
    /// each value is read and counted once (a new directory outside the
    /// store; the caller removes it).
    DryRun { map_dir: PathBuf },
}

/// The options of a run.
pub struct RehashOptions<'a> {
    /// The hash of the new objects. In [`Mode::Rewrite`] the store must be
    /// open with this hasher.
    pub target: &'static dyn ObjectHasher,
    pub mode: Mode,
    /// Least time between two calls of `progress`.
    pub progress_every: Duration,
    /// Called with the running counts.
    pub progress: Option<&'a mut dyn FnMut(&Stats)>,
    /// For crash tests: stop with [`RehashError::Stopped`] right after this
    /// many rewritten values, with no sync and no cleanup.
    #[doc(hidden)]
    pub stop_after_values: Option<u64>,
    /// The boundary salt of the store (`prolly::Config::with_salt`): the
    /// rebuilt trees cut as the store's writers do.
    pub tree_salt: Option<[u8; 32]>,
}

/// Counts of a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Roots to do (the tree of the head and of every ref target).
    pub roots_total: u64,
    pub roots_done: u64,
    /// Values (contents and nodes) read, and their bytes.
    pub values_read: u64,
    pub bytes_read: u64,
    /// Values written again under the target hash.
    pub values_written: u64,
    /// Values found in the old-to-new map (done before in this run).
    pub map_hits: u64,
    /// Objects put into the copy (a repeated object counts again), and their
    /// bytes before compression.
    pub objects_written: u64,
    pub stored_bytes_written: u64,
    /// Objects of another tag in the values that a real run rewrites, and
    /// the bytes of those values (an estimate of the work; dry-run only).
    pub other_tag_objects: u64,
    pub other_tag_bytes: u64,
    /// Refcount rows dropped: their object is missing and no manifest of
    /// the root uses it.
    pub stale_refcounts: u64,
}

/// Why a run stopped.
#[derive(Debug, thiserror::Error)]
pub enum RehashError {
    #[error("cannot read the {what} {}: {source}", .key.to_hex())]
    Read { what: &'static str, key: ObjectKey, source: chunk_store::Error },
    #[error("cannot write a new object: {0}")]
    Write(chunk_store::Error),
    #[error("damaged metadata: {0}")]
    Corrupt(String),
    #[error("rehash temp files: {0}")]
    Io(#[from] std::io::Error),
    #[error("the store writes with {store}, not with the target {target}")]
    WrongHasher { store: &'static str, target: &'static str },
    #[error("stopped after {0} rewritten values")]
    Stopped(u64),
}

/// A refcount sort row: new key, count (big-endian), row index
/// (big-endian). The index keeps two equal rows apart: the sorter removes
/// identical rows.
const REF_ROW: usize = KEY_BYTES + 16;

struct Walker<'c, 'a> {
    /// The store that is read.
    src: &'c ChunkStore,
    /// The store that is written (in a dry run it is not used).
    dst: &'c ChunkStore,
    target: &'static dyn ObjectHasher,
    /// The directory of the map file (and in a real run of the sort files).
    map_dir: PathBuf,
    dry: bool,
    map: KeyMap,
    stats: Stats,
    progress: Option<&'a mut dyn FnMut(&Stats)>,
    every: Duration,
    last: Instant,
    stop_after: Option<u64>,
    tree_salt: Option<[u8; 32]>,
}

impl Walker<'_, '_> {
    fn dry(&self) -> bool {
        self.dry
    }

    fn tick(&mut self, force: bool) {
        if let Some(p) = self.progress.as_mut()
            && (force || self.last.elapsed() >= self.every)
        {
            p(&self.stats);
            self.last = Instant::now();
        }
    }

    fn hit(&mut self, kind: Kind, old: &ObjectKey) -> Result<Option<ObjectKey>, RehashError> {
        let got = self.map.get(kind, old)?;
        if got.is_some() {
            self.stats.map_hits += 1;
        }
        Ok(got)
    }

    /// End a value of `len` bytes: the new key from the writer (counted as
    /// rewritten), or in a dry-run the old key, with the objects of its
    /// tree that have another tag counted.
    fn done(&mut self, kind: Kind, what: &'static str, old: ObjectKey, len: u64, w: Option<FileWriter>) -> Result<ObjectKey, RehashError> {
        let new = match w {
            Some(w) => {
                let new = to_key(w.finish(self.dst).map_err(RehashError::Write)?);
                self.stats.values_written += 1;
                new
            }
            None => {
                let tag = self.target.tag();
                let mut other = 0u64;
                for_each_file_object(self.src, to_id(&old), |id| other += u64::from(id.tag() != tag))
                    .map_err(|source| RehashError::Read { what, key: old, source })?;
                if other > 0 {
                    self.stats.other_tag_objects += other;
                    self.stats.other_tag_bytes += len;
                }
                old
            }
        };
        self.mapped(kind, old, new)
    }

    /// End a root record or a manifest list (one engine object or a tree of
    /// pages, no file value): the new key from the writer, or in a dry run the
    /// old key, with the pages that have another tag counted (`pages`).
    fn done_pages(&mut self, kind: Kind, old: ObjectKey, len: u64, new: Option<ObjectKey>, other: u64) -> Result<ObjectKey, RehashError> {
        let new = match new {
            Some(new) => {
                self.stats.values_written += 1;
                new
            }
            None => {
                if other > 0 {
                    self.stats.other_tag_objects += other;
                    self.stats.other_tag_bytes += len;
                }
                old
            }
        };
        self.mapped(kind, old, new)
    }

    /// Record `old -> new` and end the value (the stop of crash tests, the
    /// progress call).
    fn mapped(&mut self, kind: Kind, old: ObjectKey, new: ObjectKey) -> Result<ObjectKey, RehashError> {
        self.map.insert(kind, &old, &new)?;
        if let Some(n) = self.stop_after
            && self.stats.values_written == n
            && !self.dry()
        {
            return Err(RehashError::Stopped(n));
        }
        self.tick(false);
        Ok(new)
    }

    /// The new root of the manifest tree `old`: rebuilt under the target
    /// hash with each manifest list translated (see the module doc). In a
    /// dry run the old root, with the tree nodes of another tag counted.
    fn manifest_tree(&mut self, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        let kind = Kind::ManifestTree;
        if let Some(new) = self.hit(kind, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let what = "manifest tree";
        let err = |e: prolly::Error| match e {
            prolly::Error::Store(source) => RehashError::Read { what, key: old, source },
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let werr = |e: prolly::Error| match e {
            prolly::Error::Store(e) => RehashError::Write(e),
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let ctx = prolly::Ctx::uncached(src);
        let cfg = prolly::Config::DEFAULT.with_salt(self.tree_salt);
        let mut b = (!self.dry()).then(|| prolly::Builder::new(dst, cfg).with_kind(crate::kinds::K_MAP_MANIFEST));
        for e in prolly::iter_in(&ctx, &to_id(&old)).map_err(err)? {
            let (k, v) = e.map_err(err)?;
            if k.len() != 8 || v.len() != KEY_BYTES {
                return Err(RehashError::Corrupt(format!(
                    "{what} {}: entry of a {}-byte key and a {}-byte value", old.to_hex(), k.len(), v.len()
                )));
            }
            let new = self.manifest_list(ObjectKey::read(&v, 0))?;
            if let Some(b) = b.as_mut() {
                b.push(&k, &new.0).map_err(werr)?;
            }
        }
        self.stats.values_read += 1;
        let new = match b {
            Some(b) => {
                let (root, _) = b.finish().map_err(werr)?;
                self.stats.values_written += 1;
                to_key(root)
            }
            None => {
                let tag = self.target.tag();
                let mut other = 0u64;
                prolly::visit(&ctx, &to_id(&old), &mut |n| {
                    other += u64::from(n.id.tag() != tag);
                    true
                })
                .map_err(err)?;
                self.stats.other_tag_objects += other;
                old
            }
        };
        self.mapped(kind, old, new)
    }

    /// The new root of the xattr tree `old`: read in key order with a
    /// cursor (the keys hold no content address and do not change), an
    /// inline value copied, a spilled value byte-copied (`value`, once per
    /// old key), and the entries pushed into a `prolly::Builder` of the
    /// target store. In a dry run the old root, with the tree nodes of
    /// another tag counted.
    fn xattr_tree(&mut self, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        use crate::pmap::TreeValue;
        use crate::xattr::XattrValue;
        let kind = Kind::XattrTree;
        if let Some(new) = self.hit(kind, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let what = "xattr tree";
        let err = |e: prolly::Error| match e {
            prolly::Error::Store(source) => RehashError::Read { what, key: old, source },
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let werr = |e: prolly::Error| match e {
            prolly::Error::Store(e) => RehashError::Write(e),
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let ctx = prolly::Ctx::uncached(src);
        let cfg = prolly::Config::DEFAULT.with_salt(self.tree_salt);
        let mut b = (!self.dry()).then(|| prolly::Builder::new(dst, cfg).with_kind(crate::kinds::K_MAP_XATTR));
        for e in prolly::iter_in(&ctx, &to_id(&old)).map_err(err)? {
            let (k, v) = e.map_err(err)?;
            let corrupt = |m: String| RehashError::Corrupt(format!("{what} {}: {m}", old.to_hex()));
            if k.len() < 9 {
                return Err(corrupt(format!("entry of a {}-byte key", k.len())));
            }
            let new = match XattrValue::decode(&v).map_err(corrupt)? {
                XattrValue::Spilled(key) => Some(XattrValue::Spilled(self.value("xattr value", key)?).encode()),
                XattrValue::Inline(_) => None,
            };
            if let Some(b) = b.as_mut() {
                b.push(&k, new.as_deref().unwrap_or(&v)).map_err(werr)?;
            }
        }
        self.stats.values_read += 1;
        let new = match b {
            Some(b) => {
                let (root, _) = b.finish().map_err(werr)?;
                self.stats.values_written += 1;
                to_key(root)
            }
            None => {
                let tag = self.target.tag();
                let mut other = 0u64;
                prolly::visit(&ctx, &to_id(&old), &mut |n| {
                    other += u64::from(n.id.tag() != tag);
                    true
                })
                .map_err(err)?;
                self.stats.other_tag_objects += other;
                old
            }
        };
        self.mapped(kind, old, new)
    }

    /// The new root of a tree `old` whose entries hold no key (the inode
    /// tree, the directory tree): read in key order with a cursor, each
    /// entry checked with `ok` (key, value) and copied as it is, and pushed
    /// into a `prolly::Builder` of the target store; only the node IDs
    /// change. In a dry run the old root, with the tree nodes of another tag
    /// counted.
    fn copy_tree(&mut self, kind: Kind, what: &'static str, ok: fn(&[u8], &[u8]) -> bool, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        if let Some(new) = self.hit(kind, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let err = |e: prolly::Error| match e {
            prolly::Error::Store(source) => RehashError::Read { what, key: old, source },
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let werr = |e: prolly::Error| match e {
            prolly::Error::Store(e) => RehashError::Write(e),
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let ctx = prolly::Ctx::uncached(src);
        let cfg = prolly::Config::DEFAULT.with_salt(self.tree_salt);
        // Only the inode tree and the directory tree come here.
        let map_kind = match kind {
            Kind::InodeTree => crate::kinds::K_MAP_INODE,
            _ => crate::kinds::K_MAP_DIR,
        };
        let mut b = (!self.dry()).then(|| prolly::Builder::new(dst, cfg).with_kind(map_kind));
        for e in prolly::iter_in(&ctx, &to_id(&old)).map_err(err)? {
            let (k, v) = e.map_err(err)?;
            if !ok(&k, &v) {
                return Err(RehashError::Corrupt(format!(
                    "{what} {}: entry of a {}-byte key and a {}-byte value", old.to_hex(), k.len(), v.len()
                )));
            }
            if let Some(b) = b.as_mut() {
                b.push(&k, &v).map_err(werr)?;
            }
        }
        self.stats.values_read += 1;
        let new = match b {
            Some(b) => {
                let (root, _) = b.finish().map_err(werr)?;
                self.stats.values_written += 1;
                to_key(root)
            }
            None => {
                let tag = self.target.tag();
                let mut other = 0u64;
                prolly::visit(&ctx, &to_id(&old), &mut |n| {
                    other += u64::from(n.id.tag() != tag);
                    true
                })
                .map_err(err)?;
                self.stats.other_tag_objects += other;
                old
            }
        };
        self.mapped(kind, old, new)
    }

    /// The new key of the value `old` (file content or a spilled xattr
    /// value): its bytes streamed into a new writer.
    fn value(&mut self, what: &'static str, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        if let Some(new) = self.hit(Kind::Value, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let err = |source| RehashError::Read { what, key: old, source };
        let mut r = FileReader::open(src, to_id(&old)).map_err(err)?;
        let len = r.len();
        let mut w = (!self.dry()).then(FileWriter::new);
        let mut off = 0u64;
        while off < len {
            let b = r.read(src, off, WINDOW).map_err(err)?;
            if b.is_empty() {
                return Err(RehashError::Corrupt(format!("{what} {}: short read at {off}", old.to_hex())));
            }
            if let Some(w) = w.as_mut() {
                w.write(dst, &b).map_err(RehashError::Write)?;
            }
            off += b.len() as u64;
        }
        self.stats.values_read += 1;
        self.stats.bytes_read += len;
        self.done(Kind::Value, what, old, len, w)
    }

    /// The new key of the manifest list `old`: each content key translated,
    /// in the same order. One page for each level of the old list is in RAM,
    /// and one for each level of the new list.
    fn manifest_list(&mut self, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        let kind = Kind::ManifestList;
        if let Some(new) = self.hit(kind, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let what = "manifest list";
        let mut w = (!self.dry()).then(|| crate::manifest_pages::PageWriter::new(dst));
        let (mut count, mut other) = (0u64, 0u64);
        let tag = self.target.tag();
        // An error of the translation stops the walk; the walk gets a plain
        // error, and the real one is in `failed`.
        let mut failed: Option<RehashError> = None;
        let walked = crate::manifest_pages::walk_pages(
            src,
            &old,
            &mut |page| {
                other += u64::from(page.tag() != tag);
                Ok(())
            },
            &mut |k| {
                let put = match self.value("file content", k) {
                    Ok(new) => w.as_mut().map_or(Ok(()), |w| w.push(new).map_err(RehashError::Write)),
                    Err(e) => Err(e),
                };
                put.map_err(|e| {
                    failed = Some(e);
                    slicefs_traits::metadata::MetaError::Corrupted("the translation stopped".into())
                })?;
                count += 1;
                Ok(())
            },
        );
        if let Some(e) = failed {
            return Err(e);
        }
        walked.map_err(|e| match e {
            slicefs_traits::metadata::MetaError::Io(io) => RehashError::Io(io),
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        })?;
        let new = match w {
            Some(w) => Some(w.finish().map_err(RehashError::Write)?),
            None => None,
        };
        let len = count * KEY_BYTES as u64;
        self.stats.values_read += 1;
        self.stats.bytes_read += len;
        self.done_pages(kind, old, len, new, other)
    }

    /// The new root of the refcount tree `old`: read in key order with a
    /// cursor, each content key translated (a row whose content is missing
    /// is stale and dropped), the rows sorted by their new keys with the
    /// external sorter, the counts of one new key summed (saturating), and
    /// the rows pushed into a `prolly::Builder` of the target store. In a
    /// dry run the old root, with the tree nodes of another tag counted.
    fn refcount_tree(&mut self, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        let kind = Kind::RefcountTree;
        if let Some(new) = self.hit(kind, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let what = "refcount tree";
        let err = |e: prolly::Error| match e {
            prolly::Error::Store(source) => RehashError::Read { what, key: old, source },
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let werr = |e: prolly::Error| match e {
            prolly::Error::Store(e) => RehashError::Write(e),
            e => RehashError::Corrupt(format!("{what} {}: {e}", old.to_hex())),
        };
        let ctx = prolly::Ctx::uncached(src);
        let mut sorter = if self.dry() {
            None
        } else {
            let tmp = Arc::new(TmpDir::new(&self.map_dir)?);
            let cfg = SortCfg { chunk_records: extsort::SORT_CHUNK_BYTES / REF_ROW, fan_in: extsort::MERGE_FAN_IN };
            Some(Sorter::<REF_ROW>::new(tmp, "refcounts", cfg))
        };
        let mut row = 0u64;
        for e in prolly::iter_in(&ctx, &to_id(&old)).map_err(err)? {
            let (k, v) = e.map_err(err)?;
            if k.len() != KEY_BYTES || v.len() != 8 {
                return Err(RehashError::Corrupt(format!(
                    "{what} {}: entry of a {}-byte key and a {}-byte value", old.to_hex(), k.len(), v.len()
                )));
            }
            let new = match self.value("file content", ObjectKey::read(&k, 0)) {
                Ok(new) => new,
                // No manifest of this root uses it (the manifests were
                // translated first): a stale count.
                Err(RehashError::Read { source: chunk_store::Error::Missing(_), .. }) => {
                    self.stats.stale_refcounts += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(s) = sorter.as_mut() {
                let mut rec = [0u8; REF_ROW];
                rec[..KEY_BYTES].copy_from_slice(&new.0);
                rec[KEY_BYTES..KEY_BYTES + 8].copy_from_slice(&u64::from_le_bytes(v[..8].try_into().unwrap()).to_be_bytes());
                rec[KEY_BYTES + 8..].copy_from_slice(&row.to_be_bytes());
                s.push(rec)?;
            }
            row += 1;
        }
        self.stats.values_read += 1;
        let Some(sorter) = sorter else {
            let tag = self.target.tag();
            let mut other = 0u64;
            prolly::visit(&ctx, &to_id(&old), &mut |n| {
                other += u64::from(n.id.tag() != tag);
                true
            })
            .map_err(err)?;
            self.stats.other_tag_objects += other;
            return self.mapped(kind, old, old);
        };
        // One pass: the rows of one new key are next to each other.
        let sorted = sorter.finish()?;
        let mut b = prolly::Builder::new(dst, prolly::Config::DEFAULT.with_salt(self.tree_salt)).with_kind(crate::kinds::K_MAP_REFCOUNT);
        let mut cur: Option<([u8; KEY_BYTES], u64)> = None;
        let mut rd = sorted.reader()?;
        loop {
            let next = rd.next_rec()?.map(|rec| {
                let k: [u8; KEY_BYTES] = rec[..KEY_BYTES].try_into().unwrap();
                (k, u64::from_be_bytes(rec[KEY_BYTES..KEY_BYTES + 8].try_into().unwrap()))
            });
            match (cur, next) {
                (Some((k, sum)), Some((nk, c))) if k == nk => cur = Some((k, sum.saturating_add(c))),
                (c, n) => {
                    if let Some((k, sum)) = c {
                        b.push(&k, &sum.to_le_bytes()).map_err(werr)?;
                    }
                    if n.is_none() {
                        break;
                    }
                    cur = n;
                }
            }
        }
        let (root, _) = b.finish().map_err(werr)?;
        self.stats.values_written += 1;
        self.mapped(kind, old, to_key(root))
    }

    /// The new key of a root record: its five keys translated, the other
    /// fields copied.
    fn root(&mut self, old: ObjectKey) -> Result<ObjectKey, RehashError> {
        if let Some(new) = self.hit(Kind::Root, &old)? {
            return Ok(new);
        }
        let (src, dst) = (self.src, self.dst);
        let err = |source| RehashError::Read { what: "root record", key: old, source };
        let mut rec = src.read(&to_id(&old)).map_err(err)?;
        if rec.len() != root_rec::SIZE {
            return Err(RehashError::Corrupt(format!("root record {}: {} bytes, not {}", old.to_hex(), rec.len(), root_rec::SIZE)));
        }
        let at = |rec: &[u8], o: usize| ObjectKey::read(rec, o);
        enum Field {
            Manifest,
            Refcount,
            Xattr,
            Inode,
            Dir,
        }
        // An inode entry: an 8-byte ino and a 56- or 72-byte inline record.
        let inode_ok = |k: &[u8], v: &[u8]| k.len() == 8 && (v.len() == 56 || v.len() == 72);
        // A directory entry: a directory ino and a name, a 9-byte value.
        let dir_ok = |k: &[u8], v: &[u8]| k.len() >= 9 && v.len() == 9;
        // The manifests before the refcounts: a refcount row that no
        // manifest uses is stale.
        let fields = [
            (root_rec::INODE_DATA, Field::Inode),
            (root_rec::DIR_DATA, Field::Dir),
            (root_rec::XATTR_DATA, Field::Xattr),
            (root_rec::MANIFEST_DATA, Field::Manifest),
            (root_rec::REFCOUNTS, Field::Refcount),
        ];
        for (o, f) in fields {
            let key = at(&rec, o);
            let new = match f {
                Field::Manifest => self.manifest_tree(key)?,
                Field::Refcount => self.refcount_tree(key)?,
                Field::Xattr => self.xattr_tree(key)?,
                Field::Inode => self.copy_tree(Kind::InodeTree, "inode tree", inode_ok, key)?,
                Field::Dir => self.copy_tree(Kind::DirTree, "directory tree", dir_ok, key)?,
            };
            rec[o..o + KEY_BYTES].copy_from_slice(&new.0);
        }
        self.stats.values_read += 1;
        self.stats.bytes_read += root_rec::SIZE as u64;
        let new = if self.dry() { None } else { Some(crate::store_io::put_object(dst, crate::kinds::K_ROOT, &rec).map_err(RehashError::Write)?) };
        let other = u64::from(self.dry() && old.tag() != self.target.tag());
        self.done_pages(Kind::Root, old, root_rec::SIZE as u64, new, other)
    }
}

/// Copy every value of each root of `roots` from `src` into `dst` under
/// `opts.target`, and return the new roots, in the same order, with the
/// counts. Every value is written to `dst`, also one whose key already has the
/// target tag: `dst` has none of them. In [`Mode::Rewrite`], `dst` must be
/// open with the target hasher and the profile of the new store; the caller
/// syncs `dst` before it uses the new roots. `src` is only read. In
/// [`Mode::DryRun`] nothing is written and `dst` is not used (pass `src`).
pub fn rehash_roots(src: &ChunkStore, dst: &ChunkStore, roots: &RootSet, opts: RehashOptions<'_>) -> Result<(RootSet, Stats), RehashError> {
    let (map_dir, dry) = match opts.mode {
        Mode::Rewrite { map_dir } => {
            if dst.hasher().tag() != opts.target.tag() {
                return Err(RehashError::WrongHasher { store: dst.hasher().name(), target: opts.target.name() });
            }
            (map_dir, false)
        }
        Mode::DryRun { map_dir } => (map_dir, true),
    };
    let map = KeyMap::on_disk(&map_dir)?;
    let before = dst.put_counts();
    let mut w = Walker {
        src,
        dst,
        target: opts.target,
        map_dir,
        dry,
        map,
        stats: Stats { roots_total: roots.roots.len() as u64, ..Stats::default() },
        progress: opts.progress,
        every: opts.progress_every,
        last: Instant::now(),
        stop_after: opts.stop_after_values,
        tree_salt: opts.tree_salt,
    };
    let mut new = Vec::with_capacity(roots.roots.len());
    for root in &roots.roots {
        w.tick(true);
        new.push(w.root(*root)?);
        w.stats.roots_done += 1;
        w.tick(true);
    }
    let after = dst.put_counts();
    w.stats.objects_written = after.puts.saturating_sub(before.puts);
    w.stats.stored_bytes_written = after.bytes.saturating_sub(before.bytes);
    w.tick(true);
    Ok((RootSet { roots: new }, w.stats))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use chunk_store::file::file_objects;
    use chunk_store::hash::TestKeyedBlake3;
    use storage::mem_shared::{MemShared, Switch};
    use storage::SharedPacks;
    use chunk_store::{Blake3_256, ChunkProfile, Options};
    use slicefs_traits::metadata::{InodeMeta, MetadataStore};

    use crate::store::{content_keys, referenced_roots, tree_nodes, DictMetadataStore};
    use crate::store_io::{get_value, put_value, to_id, NodeReader, StoreIo};

    const KEYED: &dyn ObjectHasher = &TestKeyedBlake3;
    const BLAKE3: &dyn ObjectHasher = &Blake3_256;

    fn open(mem: &Arc<MemShared>, hasher: &'static dyn ObjectHasher) -> Arc<ChunkStore> {
        let opts = Options { hasher, ..crate::refs::options() };
        Arc::new(ChunkStore::on_mem(mem.clone(), opts).unwrap())
    }

    fn io(cs: &Arc<ChunkStore>) -> Arc<Mutex<StoreIo>> {
        Arc::new(Mutex::new(StoreIo::new("/unused", Arc::clone(cs))))
    }

    fn load(cs: &Arc<ChunkStore>, root: &ObjectKey) -> DictMetadataStore {
        DictMetadataStore::load_from_root(io(cs), root).unwrap()
    }

    fn noise(seed: u64, n: usize) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    fn rewrite<'a>(target: &'static dyn ObjectHasher, dir: &Path) -> RehashOptions<'a> {
        RehashOptions {
            target,
            mode: Mode::Rewrite { map_dir: dir.join("rehash-tmp") },
            progress_every: Duration::from_secs(3600),
            progress: None,
            stop_after_values: None,
            tree_salt: None,
        }
    }

    fn one(root: ObjectKey) -> RootSet {
        RootSet { roots: vec![root] }
    }

    /// A file `name` in `parent` with `bytes` as its content and a refcount.
    fn add_file(m: &DictMetadataStore, cs: &ChunkStore, parent: u64, name: &str, bytes: &[u8]) -> (u64, ObjectKey) {
        let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
        m.link(parent, name, ino).unwrap();
        let key = put_value(cs, bytes).unwrap();
        m.set_manifest(ino, &[key]).unwrap();
        m.increment_refcount(&key);
        let mut meta = m.get_inode(ino).unwrap();
        meta.size = bytes.len() as u64;
        m.update_inode(&meta).unwrap();
        (ino, key)
    }

    /// A BLAKE3-256 store with every kind of node; returns the root.
    fn build(mem: &Arc<MemShared>) -> ObjectKey {
        let cs = open(mem, BLAKE3);
        let m = DictMetadataStore::new(io(&cs));
        let r = m.root_ino();
        add_file(&m, &cs, r, "empty", &[]);
        let (ten, _) = add_file(&m, &cs, r, "ten", b"0123456789");
        add_file(&m, &cs, r, "random", &noise(1, 300 << 10));
        let mut sparse = noise(2, 2 << 20);
        sparse[512 << 10..(512 << 10) + (1 << 20)].fill(0);
        add_file(&m, &cs, r, "sparse", &sparse);
        let sub = m.create_directory(r, "sub", &InodeMeta::new_directory(0, 0, 0, 0o40755)).unwrap();
        let shared = noise(3, 20_000);
        add_file(&m, &cs, sub, "a", &shared);
        add_file(&m, &cs, sub, "b", &shared);
        m.set_xattr(ten, "user.note", b"hello").unwrap();
        m.commit().unwrap()
    }

    type Node = (InodeMeta, Vec<(String, Vec<u8>)>, String, u64);

    /// Each path with its inode, xattrs, a digest of its bytes and the
    /// refcount of its content.
    fn tree(m: &DictMetadataStore, cs: &ChunkStore) -> BTreeMap<String, Node> {
        let mut out = BTreeMap::new();
        let mut todo = vec![(String::new(), m.root_ino())];
        while let Some((path, ino)) = todo.pop() {
            let meta = m.get_inode(ino).unwrap();
            let mut xattrs: Vec<_> = m
                .list_xattrs(ino)
                .unwrap()
                .into_iter()
                .map(|n| {
                    let v = m.get_xattr(ino, &n).unwrap();
                    (n, v)
                })
                .collect();
            xattrs.sort();
            let (digest, count) = if meta.mode & 0o170_000 == 0o040_000 {
                for e in m.list_directory(ino).unwrap() {
                    if e.name != "." && e.name != ".." {
                        todo.push((format!("{path}/{}", e.name), e.ino));
                    }
                }
                (String::new(), 0)
            } else {
                let keys = m.get_manifest(ino).unwrap();
                let mut all = Vec::new();
                for k in &keys {
                    all.extend(get_value(cs, k).unwrap());
                }
                let d: String = Blake3_256.digest(&all).iter().map(|b| format!("{b:02x}")).collect();
                (d, keys.first().map_or(0, |k| m.get_refcount(k)))
            };
            out.insert(path, (meta, xattrs, digest, count));
        }
        out
    }

    /// Every object of every key of `root` has `tag`.
    fn assert_one_tag(cs: &Arc<ChunkStore>, root: &ObjectKey, tag: u8) {
        let mut nr = NodeReader(Arc::clone(cs));
        let mut keys = referenced_roots(&mut nr, root).unwrap();
        keys.extend(content_keys(&mut nr, root).unwrap());
        for k in &keys {
            for id in file_objects(cs, to_id(k)).unwrap() {
                assert_eq!(id.tag(), tag, "object {id:?} of {k:?}");
            }
        }
        // A tree node is one object (not a file value).
        let nodes = tree_nodes(&mut nr, root).unwrap();
        assert!(!nodes.is_empty());
        for k in &nodes {
            assert_eq!(k.tag(), tag, "tree node {k:?}");
        }
    }

    /// The copy of a store: its own `MemShared`, the store open on it, the new
    /// roots and the counts.
    struct Copy {
        mem: Arc<MemShared>,
        cs: Arc<ChunkStore>,
        roots: RootSet,
        stats: Stats,
    }

    /// Copy `roots` of the store in `src` (read only) into a new store that
    /// writes with `target`.
    fn copy_of(src: &Arc<MemShared>, roots: RootSet, target: &'static dyn ObjectHasher) -> Copy {
        let s = open_read_only(src, BLAKE3);
        let mem = Arc::new(MemShared::new());
        let cs = open(&mem, target);
        let dir = tempfile::tempdir().unwrap();
        let (roots, stats) = rehash_roots(&s, &cs, &roots, rewrite(target, dir.path())).unwrap();
        Copy { mem, cs, roots, stats }
    }

    /// A store of `mem` with the writes of `hasher` and `profile`.
    fn open_profile(mem: &Arc<MemShared>, hasher: &'static dyn ObjectHasher, profile: ChunkProfile) -> Arc<ChunkStore> {
        let opts = Options { hasher, profile, ..crate::refs::options() };
        Arc::new(ChunkStore::on_mem(mem.clone(), opts).unwrap())
    }

    #[test]
    fn a_root_copies_to_the_same_tree() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let (old, lb, ic) = {
            let cs = open(&mem, BLAKE3);
            let m = load(&cs, &root);
            (tree(&m, &cs), m.logical_bytes(), m.inode_count())
        };
        let before = (mem.pack_count(), mem.pack_bytes());
        let c = copy_of(&mem, one(root), KEYED);
        assert_eq!((mem.pack_count(), mem.pack_bytes()), before, "the source does not change");
        assert_ne!(c.roots.roots[0], root);
        assert_eq!(c.stats.roots_done, 1);
        let cs = &c.cs;
        let m = load(cs, &c.roots.roots[0]);
        assert_eq!(tree(&m, cs), old);
        assert_eq!((m.logical_bytes(), m.inode_count()), (lb, ic));
        assert_one_tag(cs, &c.roots.roots[0], KEYED.tag());
        let mut nr = NodeReader(Arc::clone(cs));
        for k in content_keys(&mut nr, &c.roots.roots[0]).unwrap() {
            let bytes = get_value(cs, &k).unwrap();
            assert_eq!(put_value(cs, &bytes).unwrap(), k, "the key of a fresh write");
        }
        // Canonical form: a commit of the loaded root writes every map again
        // and gives the same root, with no new tree object. The front does
        // not tell a new object from a repeat, so the check is the bytes that
        // the packs gain: the commit adds no more than a probe node of the
        // same size and the small fixed part of a pack (the maps are many
        // times larger).
        let stored = |cs: &ChunkStore| {
            cs.sync().unwrap();
            c.mem.pack_bytes()
        };
        let (b0, b1);
        b0 = stored(cs);
        put_value(cs, &[0xA5; 81]).unwrap();
        b1 = stored(cs);
        let probe = b1 - b0;
        assert_eq!(load(cs, &c.roots.roots[0]).commit().unwrap(), c.roots.roots[0]);
        let grew = stored(cs) - b1;
        assert!(grew <= probe + 256, "the commit added {grew} bytes, a probe node {probe}");
    }

    /// An xattr tree with many inline names over several files and one
    /// spilled value is rebuilt under the target tag: every object has it
    /// (the spilled value's chunks too), and the xattrs read the same.
    #[test]
    fn an_xattr_tree_copies_with_its_spilled_values() {
        let mem = Arc::new(MemShared::new());
        let big = noise(9, 100 << 10);
        let (root, old) = {
            let cs = open(&mem, BLAKE3);
            let m = DictMetadataStore::new(io(&cs));
            let files: Vec<u64> = (0..6).map(|i| add_file(&m, &cs, m.root_ino(), &format!("x{i}"), b"data").0).collect();
            for i in 0..300usize {
                m.set_xattr(files[i % files.len()], &format!("user.n{i:03}"), format!("value {i}").as_bytes()).unwrap();
            }
            m.set_xattr(files[2], "user.big", &big).unwrap();
            let root = m.commit().unwrap();
            let m = load(&cs, &root);
            (root, tree(&m, &cs))
        };
        let c = copy_of(&mem, one(root), KEYED);
        assert_ne!(c.roots.roots[0], root);
        assert_one_tag(&c.cs, &c.roots.roots[0], KEYED.tag());
        let m = load(&c.cs, &c.roots.roots[0]);
        assert_eq!(tree(&m, &c.cs), old);
        let with_big = old.values().filter(|n| n.1.iter().any(|(k, v)| k == "user.big" && *v == big)).count();
        assert_eq!(with_big, 1, "the spilled value is in the tree");
    }

    /// A manifest tree of more than one level is rebuilt under the target
    /// tag: every node has it, the new tree has the same entries (with
    /// the new manifest keys), and a store loaded from the new root reads
    /// every manifest.
    #[test]
    fn a_manifest_tree_copies_under_the_target_tag() {
        let mem = Arc::new(MemShared::new());
        let (files, root) = {
            let cs = open(&mem, BLAKE3);
            let m = DictMetadataStore::new(io(&cs));
            let files: Vec<u64> = (0..1_500).map(|i| add_file(&m, &cs, m.root_ino(), &format!("f{i}"), format!("{i}").as_bytes()).0).collect();
            (files, m.commit().unwrap())
        };
        let height = |cs: &ChunkStore, root: &ObjectKey| {
            let rec = crate::store_io::get_object(cs, root).unwrap();
            let tree = to_id(&ObjectKey::read(&rec, root_rec::MANIFEST_DATA));
            prolly::height(&prolly::Ctx::uncached(cs), &tree).unwrap()
        };
        let old_height = height(&open(&mem, BLAKE3), &root);
        assert!(old_height >= 2, "a tree of more than one level");
        let c = copy_of(&mem, one(root), KEYED);
        assert_eq!(height(&c.cs, &c.roots.roots[0]), old_height);
        assert_one_tag(&c.cs, &c.roots.roots[0], KEYED.tag());
        let m = load(&c.cs, &c.roots.roots[0]);
        for (i, f) in files.iter().enumerate() {
            let keys = m.get_manifest(*f).unwrap();
            assert_eq!(keys[0].tag(), KEYED.tag());
            assert_eq!(get_value(&c.cs, &keys[0]).unwrap(), format!("{i}").into_bytes());
        }
    }

    #[test]
    fn a_stale_refcount_is_dropped_and_counted() {
        let mem = Arc::new(MemShared::new());
        let stale = ObjectKey::new(0x1e, [9; 32]);
        let root = {
            let cs = open(&mem, BLAKE3);
            let m = DictMetadataStore::new(io(&cs));
            add_file(&m, &cs, m.root_ino(), "f", b"data");
            m.increment_refcount(&stale);
            m.commit().unwrap()
        };
        let c = copy_of(&mem, one(root), KEYED);
        assert_eq!(c.stats.stale_refcounts, 1);
        let m = load(&c.cs, &c.roots.roots[0]);
        assert_eq!(m.get_refcount(&stale), 0);
        let k = m.get_manifest(m.lookup(m.root_ino(), "f").unwrap()).unwrap()[0];
        assert_eq!(m.get_refcount(&k), 1);
    }

    /// A root R1 of a store and a root R2 with one more file. The same bytes each call.
    fn build_two(mem: &Arc<MemShared>) -> (ObjectKey, ObjectKey) {
        let r1 = build(mem);
        let cs = open(mem, BLAKE3);
        let m = load(&cs, &r1);
        add_file(&m, &cs, m.root_ino(), "late", &noise(4, 50_000));
        (r1, m.commit().unwrap())
    }

    /// A copy on a new store from `build_two`.
    fn run_two(pick: impl Fn(ObjectKey, ObjectKey) -> RootSet) -> (RootSet, Stats) {
        let mem = Arc::new(MemShared::new());
        let (r1, r2) = build_two(&mem);
        let c = copy_of(&mem, pick(r1, r2), KEYED);
        (c.roots, c.stats)
    }

    #[test]
    fn shared_values_are_copied_once() {
        let (new, both) = run_two(|r1, r2| RootSet { roots: vec![r2, r1] });
        let (_, s1) = run_two(|r1, _| one(r1));
        let (_, s2) = run_two(|_, r2| one(r2));
        assert!(both.map_hits > 0);
        assert!(both.values_written < s1.values_written + s2.values_written, "{both:?} {s1:?} {s2:?}");
        assert_eq!(new.roots.len(), 2);
        assert_ne!(new.roots[0], new.roots[1], "the order of the roots is kept");
        assert_eq!(both.roots_total, 2);
    }

    /// A copy writes every value, also when the source has the target hash
    /// already (a copy of a KEYED store to a KEYED store, for another chunk
    /// profile or a clean store): the new store has all of them. (An in-place
    /// rewrite kept such a value as it was.) The copy reads from the source,
    /// which is not written.
    #[test]
    fn a_value_with_the_target_tag_is_written_to_the_copy() {
        let mem = Arc::new(MemShared::new());
        let (old_file, k_old, root) = {
            let cs = open(&mem, KEYED);
            let m = DictMetadataStore::new(io(&cs));
            let (ino, k) = add_file(&m, &cs, m.root_ino(), "old", &noise(5, 40_000));
            (ino, k, m.commit().unwrap())
        };
        let src = open_read_only(&mem, KEYED);
        let dmem = Arc::new(MemShared::new());
        let dst = open(&dmem, KEYED);
        let dir = tempfile::tempdir().unwrap();
        let (new, stats) = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap();
        assert!(stats.values_written > 0 && stats.objects_written > 0, "{stats:?}");
        assert_eq!(stats.other_tag_objects, 0, "{stats:?}");
        dst.sync().unwrap();
        let m = load(&dst, &new.roots[0]);
        assert_eq!(m.get_manifest(old_file).unwrap(), vec![k_old], "the key of a fresh write is the same");
        assert_eq!(get_value(&dst, &k_old).unwrap(), noise(5, 40_000), "the bytes are in the new store");
        assert_one_tag(&dst, &new.roots[0], KEYED.tag());
    }

    #[test]
    fn a_file_byte_equal_to_a_node_gets_both_translations() {
        let mem = Arc::new(MemShared::new());
        let y_bytes = noise(7, 30_000);
        let (x, y, ky, root) = {
            let cs = open(&mem, BLAKE3);
            let m = DictMetadataStore::new(io(&cs));
            let r = m.root_ino();
            let (y, ky) = add_file(&m, &cs, r, "y", &y_bytes);
            // X holds the bytes of the page of Y's manifest list. The chunk of
            // X is the same object as that page (the same bytes), but X has its
            // own value key.
            let page = crate::manifest_pages::encode_page(0, &[ky]);
            let (x, kx) = add_file(&m, &cs, r, "x", &page);
            let root = m.commit().unwrap();
            let mut nr = NodeReader(Arc::clone(&cs));
            let list = m.manifest_digest(y).unwrap();
            assert!(file_objects(&cs, to_id(&kx)).unwrap().contains(&to_id(&list)), "X's chunk is the page of Y's list");
            assert!(content_keys(&mut nr, &root).unwrap().contains(&kx));
            (x, y, ky, root)
        };
        let c = copy_of(&mem, one(root), KEYED);
        let m = load(&c.cs, &c.roots.roots[0]);
        let read = |ino| get_value(&c.cs, &m.get_manifest(ino).unwrap()[0]).unwrap();
        assert_eq!(read(x), crate::manifest_pages::encode_page(0, &[ky]), "X keeps its old bytes");
        assert_eq!(read(y), y_bytes);
        assert_one_tag(&c.cs, &c.roots.roots[0], KEYED.tag());
    }

    fn dry<'a>(target: &'static dyn ObjectHasher, dir: &Path) -> RehashOptions<'a> {
        RehashOptions {
            target,
            mode: Mode::DryRun { map_dir: dir.join("dry-map") },
            progress_every: Duration::from_secs(3600),
            progress: None,
            stop_after_values: None,
            tree_salt: None,
        }
    }

    fn open_read_only(mem: &Arc<MemShared>, hasher: &'static dyn ObjectHasher) -> Arc<ChunkStore> {
        let opts = Options { hasher, read_only: true, ..crate::refs::options() };
        Arc::new(ChunkStore::on_mem(mem.clone(), opts).unwrap())
    }

    #[test]
    fn dry_run_writes_nothing_and_counts() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let cs = open_read_only(&mem, BLAKE3);
        let before = (mem.pack_count(), mem.pack_bytes(), cs.put_counts());
        let tmp = tempfile::tempdir().unwrap();
        let (same, stats) = rehash_roots(&cs, &cs, &one(root), dry(KEYED, tmp.path())).unwrap();
        assert_eq!(same, one(root));
        assert!(stats.values_read > 0 && stats.other_tag_objects > 0 && stats.other_tag_bytes > 0, "{stats:?}");
        assert_eq!((stats.objects_written, stats.values_written), (0, 0));
        assert_eq!((mem.pack_count(), mem.pack_bytes(), cs.put_counts()), before);
        drop(cs);

        // Every object of the source already has the target tag: none of
        // another tag is counted.
        let c = copy_of(&mem, one(root), KEYED);
        c.cs.sync().unwrap();
        let cs = open_read_only(&c.mem, KEYED);
        let (_, stats) = rehash_roots(&cs, &cs, &c.roots, dry(KEYED, tmp.path())).unwrap();
        assert_eq!(stats.other_tag_objects, 0, "{stats:?}");
        assert!(stats.values_read > 0, "{stats:?}");
    }

    #[test]
    fn progress_is_called_with_running_stats() {
        let mem = Arc::new(MemShared::new());
        let (r1, r2) = build_two(&mem);
        let src = open_read_only(&mem, BLAKE3);
        let dst = open(&Arc::new(MemShared::new()), KEYED);
        let dir = tempfile::tempdir().unwrap();
        let mut seen: Vec<Stats> = Vec::new();
        let mut f = |s: &Stats| seen.push(*s);
        let opts = RehashOptions { progress_every: Duration::ZERO, progress: Some(&mut f), ..rewrite(KEYED, dir.path()) };
        rehash_roots(&src, &dst, &RootSet { roots: vec![r2, r1] }, opts).unwrap();
        for r in 0..=2 {
            assert!(seen.iter().any(|s| s.roots_done == r), "a call with {r} roots done");
        }
        for w in seen.windows(2) {
            let (a, b) = (w[0], w[1]);
            let up = [
                (a.roots_done, b.roots_done),
                (a.values_read, b.values_read),
                (a.bytes_read, b.bytes_read),
                (a.values_written, b.values_written),
                (a.map_hits, b.map_hits),
                (a.objects_written, b.objects_written),
            ];
            assert!(up.iter().all(|(x, y)| y >= x), "{a:?} then {b:?}");
        }
        let last = seen.last().unwrap();
        assert_eq!((last.roots_done, last.roots_total), (2, 2));
        assert!(last.objects_written > 0);
    }

    #[test]
    fn stop_after_values_stops_the_run() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let src = open_read_only(&mem, BLAKE3);
        let dst = open(&Arc::new(MemShared::new()), KEYED);
        let dir = tempfile::tempdir().unwrap();
        let opts = RehashOptions { stop_after_values: Some(2), ..rewrite(KEYED, dir.path()) };
        let r = rehash_roots(&src, &dst, &one(root), opts);
        assert!(matches!(r, Err(RehashError::Stopped(2))), "{r:?}");
    }

    #[test]
    fn a_damaged_object_stops_the_run() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let src = open_read_only(&mem, BLAKE3);
        let dst = open(&Arc::new(MemShared::new()), KEYED);
        // Random bytes are stored as they are: find a piece of the random
        // file in the packs and change one byte of it.
        let piece = noise(1, 300 << 10)[100_000..100_064].to_vec();
        let mut packs = Vec::new();
        mem.each(&mut |l| {
            packs.push(l);
            Ok(())
        })
        .unwrap();
        let (name, at) = packs
            .into_iter()
            .find_map(|l| {
                let mut b = vec![0u8; l.len as usize];
                let n = mem.read(l.name, 0, &mut b).ok()?;
                b[..n].windows(piece.len()).position(|w| w == piece.as_slice()).map(|i| (l.name, i))
            })
            .expect("the random bytes in a pack");
        mem.damage(name, (at + 32) as u64);
        assert!(mem.fired(Switch::Damage) > 0);
        let dir = tempfile::tempdir().unwrap();
        let err = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap_err();
        assert!(matches!(err, RehashError::Read { source: chunk_store::Error::Corrupt(_), .. }), "{err:?}");
        assert!(err.to_string().contains("file content"), "{err}");
    }

    #[test]
    fn an_unknown_tag_stops_the_run() {
        let mem = Arc::new(MemShared::new());
        let root = {
            let cs = open(&mem, BLAKE3);
            let m = DictMetadataStore::new(io(&cs));
            let ino = m.create_inode(&InodeMeta::new_file(0, 0, 0, 0o100644)).unwrap();
            m.link(m.root_ino(), "f", ino).unwrap();
            crate::testkit::set_raw_manifest(&m, ino, &[ObjectKey::new(0x77, [1; 32])]).unwrap();
            m.commit().unwrap()
        };
        let src = open_read_only(&mem, BLAKE3);
        let dst = open(&Arc::new(MemShared::new()), KEYED);
        let dir = tempfile::tempdir().unwrap();
        let err = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap_err();
        assert!(matches!(err, RehashError::Read { source: chunk_store::Error::UnknownHash(_), .. }), "{err:?}");
        assert!(err.to_string().contains("file content"), "{err}");
    }

    /// A read error in the source stops the copy with a read error. The new
    /// store is not made whole; a copy that starts again on the same source,
    /// once the error is gone, gives the roots of a clean copy.
    #[test]
    fn a_read_error_in_the_source_stops_the_copy() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let clean = copy_of(&mem, one(root), KEYED).roots;
        let src = open_read_only(&mem, BLAKE3);
        let dmem = Arc::new(MemShared::new());
        let dst = open(&dmem, KEYED);
        let dir = tempfile::tempdir().unwrap();
        mem.fail_reads(true);
        let err = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap_err();
        assert!(matches!(err, RehashError::Read { .. }), "{err:?}");
        assert!(mem.fired(Switch::FailReads) > 0, "the failed pack read was the cause");
        mem.fail_reads(false);
        drop(dst);
        dmem.crash();
        let dst = open(&dmem, KEYED);
        let (again, _) = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap();
        assert_eq!(again, clean);
    }

    #[test]
    fn new_objects_survive_a_crash_after_sync() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let old = {
            let cs = open(&mem, BLAKE3);
            tree(&load(&cs, &root), &cs)
        };
        let c = copy_of(&mem, one(root), KEYED);
        c.cs.sync().unwrap();
        c.mem.crash();
        let cs = open(&c.mem, KEYED);
        assert_eq!(tree(&load(&cs, &c.roots.roots[0]), &cs), old);
    }

    /// A copy that stops after `n` values, with a sync or not, and a power
    /// loss on the new store: a copy that starts again on the new store ends
    /// with the roots of a clean copy and the same tree. The source is
    /// never written (its object count does not change).
    #[test]
    fn a_crash_during_the_copy_is_finished_by_a_rerun() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let old = {
            let cs = open(&mem, BLAKE3);
            tree(&load(&cs, &root), &cs)
        };
        let clean = copy_of(&mem, one(root), KEYED);
        let total = clean.stats.values_written;
        assert!(total > 12, "{total}");
        let src = open_read_only(&mem, BLAKE3);
        let src_before = (mem.pack_count(), mem.pack_bytes());
        for stop in (1..total).step_by(((total / 10).max(1)) as usize) {
            for synced in [false, true] {
                let dmem = Arc::new(MemShared::new());
                {
                    let dst = open(&dmem, KEYED);
                    let dir = tempfile::tempdir().unwrap();
                    let opts = RehashOptions { stop_after_values: Some(stop), ..rewrite(KEYED, dir.path()) };
                    let r = rehash_roots(&src, &dst, &one(root), opts);
                    assert!(matches!(r, Err(RehashError::Stopped(n)) if n == stop), "{stop}: {r:?}");
                    if synced {
                        dst.sync().unwrap();
                    }
                }
                dmem.crash();
                let dst = open(&dmem, KEYED);
                let dir = tempfile::tempdir().unwrap();
                let (again, _) = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap();
                assert_eq!(again, clean.roots, "stop {stop}, synced {synced}");
                dst.sync().unwrap();
                dmem.crash();
                let dst = open(&dmem, KEYED);
                assert_eq!(tree(&load(&dst, &again.roots[0]), &dst), old, "stop {stop}, synced {synced}");
                assert_one_tag(&dst, &again.roots[0], KEYED.tag());
            }
        }
        assert_eq!((mem.pack_count(), mem.pack_bytes()), src_before, "the source is never written");
    }

    /// A full new store (ENOSPC) stops the copy with a write error; after the
    /// space comes back and a power loss, a copy that starts again finishes.
    #[test]
    fn a_write_error_in_the_copy_fails_and_a_rerun_finishes() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let clean = copy_of(&mem, one(root), KEYED).roots;
        let src = open_read_only(&mem, BLAKE3);
        let dmem = Arc::new(MemShared::new());
        {
            // Packs of 256 KiB, so the copy seals many packs while it runs and
            // a full disk stops it (it does not wait for the final sync).
            let opts = Options { hasher: KEYED, ..crate::refs::options() };
            let dst = Arc::new(
                ChunkStore::on_mem_tuned(dmem.clone(), opts, |t| {
                    t.pack_bytes = 256 << 10;
                    t.max_object = 64 << 10;
                })
                .unwrap(),
            );
            dmem.set_space_left(Some(1 << 20));
            let dir = tempfile::tempdir().unwrap();
            let err = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap_err();
            assert!(matches!(err, RehashError::Write(_)), "{err:?}");
        }
        assert!(dmem.fired(Switch::SpaceLeft) > 0, "the full disk was the cause");
        dmem.set_space_left(None);
        dmem.crash();
        let dst = open(&dmem, KEYED);
        let dir = tempfile::tempdir().unwrap();
        let (again, _) = rehash_roots(&src, &dst, &one(root), rewrite(KEYED, dir.path())).unwrap();
        assert_eq!(again, clean);
    }

    /// A copy with another chunk profile cuts the bytes again: the same
    /// files, fewer and larger chunks, and the keys are the keys of fresh
    /// writes of the new store.
    #[test]
    fn a_copy_with_another_profile_rechunks() {
        let mem = Arc::new(MemShared::new());
        let root = build(&mem);
        let old = {
            let cs = open(&mem, BLAKE3);
            tree(&load(&cs, &root), &cs)
        };
        let big = ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap();
        let src = open_read_only(&mem, BLAKE3);
        let dmem = Arc::new(MemShared::new());
        let dst = open_profile(&dmem, BLAKE3, big);
        let dir = tempfile::tempdir().unwrap();
        let (new, _) = rehash_roots(&src, &dst, &one(root), rewrite(BLAKE3, dir.path())).unwrap();
        let m = load(&dst, &new.roots[0]);
        assert_eq!(tree(&m, &dst), old);
        let mut nr = NodeReader(Arc::clone(&dst));
        for k in content_keys(&mut nr, &new.roots[0]).unwrap().iter().filter(|k| **k != ObjectKey::ZERO) {
            let bytes = get_value(&dst, k).unwrap();
            assert_eq!(put_value(&dst, &bytes).unwrap(), *k, "the key of a fresh write under the new profile");
        }
        let random = |cs: &Arc<ChunkStore>, root: &ObjectKey| {
            let m = load(cs, root);
            let ino = m.lookup(m.root_ino(), "random").unwrap();
            file_objects(cs, to_id(&m.get_manifest(ino).unwrap()[0])).unwrap().len()
        };
        let default_chunks = random(&open(&mem, BLAKE3), &root);
        let big_chunks = random(&dst, &new.roots[0]);
        assert!(big_chunks * 4 < default_chunks, "{big_chunks} chunks against {default_chunks}");
    }
}
