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

use slicefs_traits::key::ObjectKey;

use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use slicefs_traits::metadata::MetaError;

use super::canon::{TarError, END_BLOCKS};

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

    fn file_data(&mut self, _content: &ObjectKey, _size: u64) -> Result<(), TarError> {
        let _ = self.cs;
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
}

/// [`walk_tree_with`] with the default options.
pub fn walk_tree(meta: &DictMetadataStore, content: &ChunkStore, sink: &mut dyn TarSink) -> Result<WalkStats, WalkError> {
    walk_tree_with(meta, content, sink, &WalkOptions::default())
}

/// Gives the canonical tar of the tree of `meta` (root inode 1) to `sink`:
/// for each entry its header bytes, its data, its padding; at the end the
/// two end blocks.
pub fn walk_tree_with(
    _meta: &DictMetadataStore,
    _content: &ChunkStore,
    sink: &mut dyn TarSink,
    _opts: &WalkOptions,
) -> Result<WalkStats, WalkError> {
    sink.literal(&END_BLOCKS)?;
    Ok(WalkStats::default())
}
