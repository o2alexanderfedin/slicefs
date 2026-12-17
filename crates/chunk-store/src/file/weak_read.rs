//! The READ of a [`FileReader`] with the shared decoded-chunk cache of spike
//! #685 (`Buffers::pooled_weak`), in place of the per-reader slot.
//!
//! Each chunk that is not a zero run is looked up in the cache by its id,
//! whatever its size. A live chunk is a hit: a slice of its shared buffer, no
//! fetch, no hash, no copy. A chunk that another READ loads now is a join:
//! this READ waits for that load. The other chunks are claimed (single
//! flight), fetched in one batch as before (`ChunkStore::read_many_into`),
//! checked, and put into the cache. The claims are filled before any wait,
//! so two READs never wait for each other. On an error every claim gets the
//! error, so its waiters end.

use super::*;
use pools::{Claim, LoadError, Loader, Waiter};
use storage_engine::{chunk_charge, ChunkCache, ChunkHandle};

/// The source of a cached piece: a chunk now, or the load of another READ.
enum Src {
    Ready(SharedChunk),
    Wait(Waiter<ObjectId, SharedChunk>, ObjectId, u64),
    /// Claimed by this READ: filled after the fetch.
    Pending,
}

/// The error of a load, for the waiters: the error of the store in an `Arc`.
fn shared(e: &Error) -> LoadError {
    LoadError::Failed(Arc::new(Error::Corrupt(e.to_string())))
}

/// The error of a waiter as an error of the store.
fn from_load(id: &ObjectId, e: LoadError) -> Error {
    match e {
        LoadError::Failed(inner) => Error::Corrupt(format!("chunk {id:?}: the shared load failed: {inner}")),
        LoadError::Abandoned => Error::Corrupt(format!("chunk {id:?}: the shared load stopped with no value")),
    }
}

impl FileReader {
    pub(super) fn read_into_weak(&mut self, store: &ChunkStore, cache: &ChunkCache, offset: u64, size: usize) -> Result<ReadOut> {
        let end = self.len().min(offset.saturating_add(size as u64));
        if offset >= end {
            return Ok(ReadOut::empty());
        }
        let loads = self.loads;
        let (zids, zeros) = store.zero_chunk();
        let mut pieces = Vec::new();
        let mut srcs: Vec<Src> = Vec::new();
        // The claimed chunks: their loaders, ids, lengths, and the index of
        // their source in `srcs` (filled after the fetch).
        let mut loaders: Vec<Loader<ObjectId, SharedChunk>> = Vec::new();
        // The cache entries of this READ: the reply keeps them, so the index
        // finds them while the reply lives.
        let mut keep: Vec<ChunkHandle> = Vec::new();
        let (mut ids, mut lens, mut at) = (Vec::new(), Vec::new(), Vec::new());
        let mut pos = offset;
        let walk = (|| -> Result<()> {
            while pos < end {
                self.seek(store, pos)?;
                let (leaf, base) = self.path.last().cloned().expect("seek gives a leaf");
                let mut i = leaf.starts.partition_point(|&s| s <= pos - base) - 1;
                while i < leaf.entries.len() && pos < end {
                    let (e, start) = (leaf.entries[i], base + leaf.starts[i]);
                    i += 1;
                    if e.len == 0 {
                        continue;
                    }
                    let from = (pos - start) as usize;
                    let to = (end - start).min(e.len) as usize;
                    if e.len == zeros.len() as u64 && zids.contains(&e.id) {
                        pieces.push(Piece::Zero(from..to));
                    } else {
                        pieces.push(Piece::Slot(srcs.len(), from..to));
                        match cache.claim(&e.id) {
                            Claim::Hit(h) => {
                                if h.len() as u64 != e.len {
                                    return Err(Error::Corrupt(format!("chunk {:?}: {} bytes, manifest says {}", e.id, h.len(), e.len)));
                                }
                                srcs.push(Src::Ready((*h).clone()));
                                keep.push(h);
                            }
                            Claim::Wait(w) => srcs.push(Src::Wait(w, e.id, e.len)),
                            Claim::Load(l) => {
                                at.push(srcs.len());
                                srcs.push(Src::Pending);
                                ids.push(e.id);
                                lens.push(e.len);
                                loaders.push(l);
                            }
                        }
                    }
                    pos = start + to as u64;
                }
            }
            Ok(())
        })();
        let fail = |loaders: Vec<Loader<ObjectId, SharedChunk>>, e: &Error| {
            for l in loaders {
                let _ = l.fill(Err(shared(e)));
            }
        };
        if let Err(e) = walk {
            fail(loaders, &e);
            return Err(e);
        }
        let mut counts = ReadCounts { reads: 1, decodes: ids.len() as u64, ..ReadCounts::default() };
        if !ids.is_empty() {
            let limit = (end - offset).saturating_add(store.profile().max() as u64);
            let f = match store.read_many_into(&ids, limit) {
                Ok(f) => f,
                Err(e) => {
                    fail(loaders, &e);
                    return Err(e);
                }
            };
            for (k, (id, len)) in ids.iter().zip(&lens).enumerate() {
                let n = f.bytes(k).len();
                if n as u64 != *len {
                    let e = Error::Corrupt(format!("chunk {id:?}: {n} bytes, manifest says {len}"));
                    fail(loaders, &e);
                    return Err(e);
                }
            }
            counts.preads = f.preads();
            counts.extent_bytes = f.extent_bytes();
            counts.decoded_bytes = f.decoded_bytes();
            let batch = Batch::new(f);
            // Fill every claim before any wait below.
            for (k, l) in loaders.into_iter().enumerate() {
                let c = batch.chunk(k);
                let charge = chunk_charge(&c);
                srcs[at[k]] = Src::Ready(c.clone());
                if let Ok(h) = l.fill(Ok((c, charge))) {
                    keep.push(h);
                }
            }
        }
        let mut chunks = Vec::with_capacity(srcs.len());
        for s in srcs {
            chunks.push(match s {
                Src::Ready(c) => c,
                Src::Pending => unreachable!("every claim of this READ is filled"),
                Src::Wait(w, id, len) => {
                    let h = w.wait().map_err(|e| from_load(&id, e))?;
                    if h.len() as u64 != len {
                        return Err(Error::Corrupt(format!("chunk {:?}: {} bytes, manifest says {len}", h.key(), h.len())));
                    }
                    let c = (*h).clone();
                    keep.push(h);
                    c
                }
            });
        }
        let out = ReadOut::assemble(&pieces, zeros, &chunks, None, &store.buffers()).keep(keep);
        counts.copied_bytes = out.own_len() as u64;
        counts.node_loads = self.loads - loads;
        store.note_read(&counts);
        Ok(out)
    }
}
