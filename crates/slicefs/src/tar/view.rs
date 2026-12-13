//! The stored tar view of a tree (D-1 and D-2 of Phase 49, OBJ-07).
//!
//! A view is the canonical tar of a stored tree (the walk of [`super::tree`])
//! kept as an SFM1 manifest, which a commit object links (`Commit::view`).
//! [`ViewSink`] is the sink of the walk that makes it:
//!
//! - the literal bytes (headers, padding, end blocks) go through a
//!   [`FileWriter`]: they are cut into new chunks;
//! - the data of a file goes in as the level-0 chunks of the file content,
//!   by ID ([`FileWriter::push_chunk`]): no file byte is read, hashed or
//!   stored again.
//!
//! So the view and a fresh stream of the same tree ([`super::tree::StreamSink`])
//! are the same bytes by construction, and two seeds of one tree give the
//! same view root (D-3). The RAM of a build is the RAM of the walk and of one
//! [`FileWriter`]; it does not grow with the size of a file or of the tree.

use std::io::Write;

use chunk_store::file::{for_each_entry, FileReader, FileWriter};
use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::{to_id, to_key};
use slicefs_traits::key::ObjectKey;

use super::canon::TarError;
use super::tree::{walk_tree_with, TarSink, WalkError, WalkOptions, WalkStats};

/// The read size of [`read_view`]: its RAM does not grow with the view.
const COPY_BUF: usize = 64 * 1024;

/// Counts of a view build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewStats {
    /// Bytes of the view.
    pub bytes: u64,
    /// Literal bytes of the view (headers, padding, end blocks).
    pub literal_bytes: u64,
    /// Runs of literal bytes: each run ends at the data of a file or at the
    /// end of the view, so it is cut into one or more new chunks.
    pub literal_runs: u64,
    /// File chunks that the view names by ID (level-0 entries of file
    /// contents).
    pub shared_chunks: u64,
}

/// A [`TarSink`] that stores the tar bytes as an SFM1 manifest in a chunk
/// store: literal bytes as new chunks, file data as the chunks of the file.
pub struct ViewSink<'a> {
    cs: &'a ChunkStore,
    w: FileWriter,
    /// Literal bytes since the last file data.
    pending: bool,
    stats: ViewStats,
}

impl<'a> ViewSink<'a> {
    /// A sink that stores the view into `cs`, the chunk store that holds the
    /// file contents.
    pub fn new(cs: &'a ChunkStore) -> Self {
        ViewSink { cs, w: FileWriter::new(), pending: false, stats: ViewStats::default() }
    }

    /// Ends the view: the key of its root node, and its counts.
    pub fn finish(mut self) -> Result<(ObjectKey, ViewStats), TarError> {
        self.end_run();
        self.stats.bytes = self.w.len();
        let root = self.w.finish(self.cs).map_err(std::io::Error::other)?;
        Ok((to_key(root), self.stats))
    }

    fn end_run(&mut self) {
        if std::mem::take(&mut self.pending) {
            self.stats.literal_runs += 1;
        }
    }
}

impl TarSink for ViewSink<'_> {
    fn literal(&mut self, bytes: &[u8]) -> Result<(), TarError> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.w.write(self.cs, bytes).map_err(std::io::Error::other)?;
        self.stats.literal_bytes += bytes.len() as u64;
        self.pending = true;
        Ok(())
    }

    /// Checks the content length first: a content that is not exactly
    /// `size` bytes long gives an error and no data. Then each level-0 entry
    /// of the content goes into the view by ID. The entries are checked
    /// again: their lengths must add up to `size` (T-49-38).
    fn file_data(&mut self, content: &ObjectKey, size: u64) -> Result<(), TarError> {
        let id = to_id(content);
        let len = FileReader::open(self.cs, id).map_err(std::io::Error::other)?.len();
        if len < size {
            return Err(TarError::ShortData { expected: size, got: len });
        }
        if len > size {
            return Err(TarError::LongData { expected: size });
        }
        self.end_run();
        let (cs, w, stats) = (self.cs, &mut self.w, &mut self.stats);
        let mut sum = 0u64;
        let mut failed = None;
        for_each_entry(cs, id, |chunk, n| {
            if failed.is_some() {
                return;
            }
            sum += n;
            stats.shared_chunks += 1;
            if let Err(e) = w.push_chunk(cs, chunk, n) {
                failed = Some(e);
            }
        })
        .map_err(std::io::Error::other)?;
        if let Some(e) = failed {
            return Err(std::io::Error::other(e).into());
        }
        if sum < size {
            return Err(TarError::ShortData { expected: size, got: sum });
        }
        if sum > size {
            return Err(TarError::LongData { expected: size });
        }
        Ok(())
    }
}

/// Stores the canonical tar of the tree of `meta` (also a tree that is not
/// committed yet) as a view in `content`. Returns the key of the view root,
/// the counts of the walk and of the view. Commit it with
/// `DictMetadataStore::set_next_view` before the next commit, or the
/// collector frees it.
pub fn build_view(meta: &DictMetadataStore, content: &ChunkStore, opts: &WalkOptions) -> Result<(ObjectKey, WalkStats, ViewStats), WalkError> {
    let mut sink = ViewSink::new(content);
    let walk = walk_tree_with(meta, content, &mut sink, opts)?;
    let (root, view) = sink.finish()?;
    Ok((root, walk, view))
}

/// Writes the bytes of the view `root` to `out`, in reads of a fixed size.
/// Returns the count of bytes.
pub fn read_view(content: &ChunkStore, root: &ObjectKey, out: &mut dyn Write) -> Result<u64, TarError> {
    let mut r = FileReader::open(content, to_id(root)).map_err(std::io::Error::other)?;
    let len = r.len();
    let mut at = 0u64;
    while at < len {
        let want = usize::try_from(len - at).map_or(COPY_BUF, |left| left.min(COPY_BUF));
        let bytes = r.read(content, at, want).map_err(std::io::Error::other)?;
        if bytes.is_empty() {
            return Err(TarError::ShortData { expected: len, got: at });
        }
        out.write_all(&bytes)?;
        at += bytes.len() as u64;
    }
    Ok(len)
}
