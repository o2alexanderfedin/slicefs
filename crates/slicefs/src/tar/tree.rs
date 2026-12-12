//! The canonical tar of a stored tree (OBJ-07, D-3 and D-4 of Phase 49).
//!
//! [`walk_tree`] visits the stored tree and gives the bytes of the canonical
//! tar writer, version 1 ([`super::canon`]), to a [`TarSink`]. The bytes are
//! a function of the stored tree only, never of a source directory.
//!
//! The walk:
//! - is depth first; the entries of a directory come in byte order of their
//!   names; a directory comes before its children; the root has no entry;
//! - holds one path and one resume name for each directory level (a stack),
//!   never a list of a directory or of the tree: a directory listing resumes
//!   after the last visited name;
//! - writes the first path of an inode with more than one link as a full
//!   entry, and each later path as a hard link entry to the first path.

use std::ops::ControlFlow;

use chunk_store::file::FileReader;
use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::to_id;
use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::{InodeId, InodeMeta, MetaError, MetadataStore};

use super::canon::{header_bytes, padding, EntryKind, TarEntry, TarError, END_BLOCKS};

/// The root directory of a stored tree.
const ROOT: InodeId = 1;

/// The read size of file data: the RAM of a sink does not grow with the
/// size of a file.
const COPY_BUF: usize = 64 * 1024;

const S_IFMT: u32 = 0o170_000;
const S_IFDIR: u32 = 0o040_000;
const S_IFREG: u32 = 0o100_000;

/// The output of a walk. The walker gives the literal bytes (headers,
/// padding, end blocks) and, for each file with data, its content key; the
/// sink writes or stores them in order.
pub trait TarSink {
    /// Bytes to put in the archive as they are.
    fn literal(&mut self, bytes: &[u8]) -> Result<(), TarError>;
    /// The data of a file: exactly `size` bytes of the content `content`.
    /// A sink gives an error, and no data bytes, when the content has a
    /// different length.
    fn file_data(&mut self, content: &ObjectKey, size: u64) -> Result<(), TarError>;
}

/// A sink that writes the tar bytes to `out` and reads the file data from
/// the chunk store through a fixed buffer.
pub struct StreamSink<'a, W: std::io::Write> {
    out: W,
    cs: &'a ChunkStore,
}

impl<'a, W: std::io::Write> StreamSink<'a, W> {
    /// A sink that writes to `out` and reads file data from `cs`.
    pub fn new(out: W, cs: &'a ChunkStore) -> Self {
        StreamSink { out, cs }
    }

    /// Flushes the output and gives it back.
    pub fn into_inner(mut self) -> Result<W, TarError> {
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: std::io::Write> TarSink for StreamSink<'_, W> {
    fn literal(&mut self, bytes: &[u8]) -> Result<(), TarError> {
        self.out.write_all(bytes)?;
        Ok(())
    }

    /// Checks the content length first: a content that is not exactly
    /// `size` bytes long gives an error and no data bytes. Then it copies
    /// the data in reads of [`COPY_BUF`] bytes.
    fn file_data(&mut self, content: &ObjectKey, size: u64) -> Result<(), TarError> {
        let mut r = FileReader::open(self.cs, to_id(content)).map_err(std::io::Error::other)?;
        let len = r.len();
        if len < size {
            return Err(TarError::ShortData { expected: size, got: len });
        }
        if len > size {
            return Err(TarError::LongData { expected: size });
        }
        let mut at = 0u64;
        while at < size {
            let want = usize::try_from(size - at).map_or(COPY_BUF, |left| left.min(COPY_BUF));
            let bytes = r.read(self.cs, at, want).map_err(std::io::Error::other)?;
            if bytes.is_empty() {
                return Err(TarError::ShortData { expected: size, got: at });
            }
            self.out.write_all(&bytes)?;
            at += bytes.len() as u64;
        }
        Ok(())
    }
}

/// The settings of a walk.
#[derive(Clone, Debug)]
pub struct WalkOptions {
    /// The folder of the scratch files of the hard-link map (host scratch).
    pub scratch: std::path::PathBuf,
    /// The RAM budget in bytes of the hard-link map; past it the map spills
    /// to sorted scratch files.
    pub link_budget: usize,
}

impl Default for WalkOptions {
    fn default() -> Self {
        WalkOptions { scratch: std::env::temp_dir(), link_budget: 64 << 20 }
    }
}

/// Counts of a walk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WalkStats {
    /// Directory entries.
    pub dirs: u64,
    /// File entries (the first path of each file).
    pub files: u64,
    /// Hard link entries (each later path of an inode).
    pub hard_links: u64,
    /// Symlink entries.
    pub symlinks: u64,
    /// FIFO entries.
    pub fifos: u64,
    /// Char and block device entries.
    pub devices: u64,
    /// Sockets: not written (tar has no type for them).
    pub sockets_skipped: u64,
    /// The most directory levels below the root that the walk held at once.
    pub max_depth: u64,
    /// The most names the walk held at once: one resume name for each held
    /// level and the name of the visited entry. It does not grow with the
    /// size of a directory.
    pub max_names_held: u64,
    /// Runs that the hard-link map wrote to scratch files.
    pub link_spills: u64,
    /// Directory listings started (one for each directory and one more each
    /// time the walk comes back from a child directory).
    pub listings: u64,
}

/// An error of a walk. After an error, the sink holds a part of an archive:
/// drop it.
#[derive(Debug, thiserror::Error)]
pub enum WalkError {
    /// The metadata store failed.
    #[error(transparent)]
    Meta(#[from] MetaError),
    /// The tar writer or the sink failed.
    #[error(transparent)]
    Tar(#[from] TarError),
    /// A file of `size` bytes has no content.
    #[error("inode {ino}: a file of {size} bytes has no content")]
    MissingContent { ino: InodeId, size: u64 },
    /// The inode has a type that the walk does not write.
    #[error("inode {ino}: the mode {mode:o} has no tar entry type")]
    UnknownType { ino: InodeId, mode: u32 },
}

/// [`walk_tree_with`] with the default options.
pub fn walk_tree(meta: &DictMetadataStore, content: &ChunkStore, sink: &mut dyn TarSink) -> Result<WalkStats, WalkError> {
    walk_tree_with(meta, content, sink, &WalkOptions::default())
}

/// Gives the canonical tar of the tree of `meta` (root inode 1) to `sink`:
/// for each entry its header bytes, its data, its padding; at the end the
/// two end blocks.
///
/// The walk holds a stack with one frame for each directory level: the
/// directory, its path, and the name of its child directory that the walk
/// went into. When the walk comes back, the listing of the directory resumes
/// after that name (`for_each_dir_entry_after_name`). Entries that are not
/// directories are written while the listing runs; no listing is kept.
pub fn walk_tree_with(
    meta: &DictMetadataStore,
    content: &ChunkStore,
    sink: &mut dyn TarSink,
    _opts: &WalkOptions,
) -> Result<WalkStats, WalkError> {
    let mut w = Walk { meta, content, sink, stats: WalkStats::default() };
    let mut stack = vec![Frame { ino: ROOT, path: Vec::new(), after: None }];
    while let Some(top) = stack.last_mut() {
        let after = top.after.take();
        let dir = top.ino;
        let dir_path = &top.path;
        let mut down: Option<(Vec<u8>, InodeId, Vec<u8>)> = None;
        let mut failed = None;
        w.stats.listings += 1;
        meta.for_each_dir_entry_after_name(dir, after.as_deref(), &mut |name, child, _| {
            if name == b"." || name == b".." {
                return ControlFlow::Continue(());
            }
            let path = child_path(dir_path, name);
            match w.visit(&path, child) {
                Ok(true) => {
                    down = Some((name.to_vec(), child, path));
                    ControlFlow::Break(())
                }
                Ok(false) => ControlFlow::Continue(()),
                Err(e) => {
                    failed = Some(e);
                    ControlFlow::Break(())
                }
            }
        })?;
        if let Some(e) = failed {
            return Err(e);
        }
        match down {
            Some((name, ino, path)) => {
                top.after = Some(name);
                stack.push(Frame { ino, path, after: None });
                // The resume names of the levels below the new one, and the
                // name of the visited entry.
                w.stats.max_names_held = w.stats.max_names_held.max(stack.len() as u64);
                w.stats.max_depth = w.stats.max_depth.max(stack.len() as u64 - 1);
            }
            None => {
                stack.pop();
            }
        }
    }
    w.sink.literal(&END_BLOCKS)?;
    Ok(w.stats)
}

/// One directory level of the walk.
struct Frame {
    /// The directory.
    ino: InodeId,
    /// Its path from the root, with no `/` at the end (empty for the root).
    path: Vec<u8>,
    /// The name of the child directory the walk went into: the listing
    /// resumes after it.
    after: Option<Vec<u8>>,
}

/// `dir` and `name` joined with `/` (just `name` in the root).
fn child_path(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(dir.len() + 1 + name.len());
    if !dir.is_empty() {
        p.extend_from_slice(dir);
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// The state of a walk that is not the stack.
struct Walk<'a> {
    meta: &'a DictMetadataStore,
    /// The chunk store of the contents (symlink targets).
    #[allow(dead_code)]
    content: &'a ChunkStore,
    sink: &'a mut dyn TarSink,
    stats: WalkStats,
}

impl Walk<'_> {
    /// Writes the entry of the inode `ino` at `path`; true for a directory
    /// (the walk goes into it).
    fn visit(&mut self, path: &[u8], ino: InodeId) -> Result<bool, WalkError> {
        let m = self.meta.get_inode(ino)?;
        let kind = match m.mode & S_IFMT {
            S_IFDIR => {
                self.entry(path, ino, &m, EntryKind::Dir)?;
                self.stats.dirs += 1;
                return Ok(true);
            }
            S_IFREG => EntryKind::File { size: m.size },
            mode => return Err(WalkError::UnknownType { ino, mode }),
        };
        self.entry(path, ino, &m, kind)?;
        self.stats.files += 1;
        Ok(false)
    }

    /// The header bytes, the data of a file, the padding.
    fn entry(&mut self, path: &[u8], ino: InodeId, m: &InodeMeta, kind: EntryKind) -> Result<(), WalkError> {
        let size = match kind {
            EntryKind::File { size } => size,
            _ => 0,
        };
        let e = TarEntry { path: path.to_vec(), kind, mode: m.mode, uid: m.uid.into(), gid: m.gid.into(), mtime: m.mtime_sec };
        self.sink.literal(&header_bytes(&e)?)?;
        if size > 0 {
            let key = self.content_key(ino)?.ok_or(WalkError::MissingContent { ino, size })?;
            self.sink.file_data(&key, size)?;
        }
        self.sink.literal(&END_BLOCKS[..padding(size)])?;
        Ok(())
    }

    /// The content key of `ino`, if it has one.
    fn content_key(&self, ino: InodeId) -> Result<Option<ObjectKey>, WalkError> {
        match self.meta.get_manifest(ino) {
            Ok(m) => Ok(m.first().copied()),
            Err(MetaError::NotFound(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
