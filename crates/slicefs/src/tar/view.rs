//! The stored tar view of a tree (D-1 of Phase 49). RED stub.

use std::io::Write;

use chunk_store::file::FileWriter;
use chunk_store::ChunkStore;
use metadata::store::DictMetadataStore;
use metadata::store_io::to_key;
use slicefs_traits::key::ObjectKey;

use super::canon::TarError;
use super::tree::{walk_tree_with, TarSink, WalkError, WalkOptions, WalkStats};

/// A [`TarSink`] that stores the tar bytes as an SFM1 manifest.
pub struct ViewSink<'a> {
    cs: &'a ChunkStore,
    w: FileWriter,
}

impl<'a> ViewSink<'a> {
    /// A sink that stores into `cs`.
    pub fn new(cs: &'a ChunkStore) -> Self {
        ViewSink { cs, w: FileWriter::new() }
    }

    /// The root of the stored view.
    pub fn finish(self) -> Result<ObjectKey, TarError> {
        Ok(to_key(self.w.finish(self.cs).map_err(std::io::Error::other)?))
    }
}

impl TarSink for ViewSink<'_> {
    fn literal(&mut self, _bytes: &[u8]) -> Result<(), TarError> {
        Ok(())
    }

    fn file_data(&mut self, _content: &ObjectKey, _size: u64) -> Result<(), TarError> {
        Ok(())
    }
}

/// Stores the canonical tar of the tree of `meta` as a view.
pub fn build_view(meta: &DictMetadataStore, content: &ChunkStore, opts: &WalkOptions) -> Result<(ObjectKey, WalkStats), WalkError> {
    let mut sink = ViewSink::new(content);
    let stats = walk_tree_with(meta, content, &mut sink, opts)?;
    Ok((sink.finish()?, stats))
}

/// Writes the bytes of the view `root` to `out`.
pub fn read_view(_content: &ChunkStore, _root: &ObjectKey, _out: &mut dyn Write) -> Result<u64, TarError> {
    Ok(0)
}
