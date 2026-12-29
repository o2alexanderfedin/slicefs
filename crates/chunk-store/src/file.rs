//! File content on the chunk store: a streaming writer that chunks with
//! FastCDC, a manifest tree of nodes, and a reader for byte ranges.
//!
//! Node format: magic `SFM1`, level `u8`, entry count `u32 LE`, then entries
//! of `ObjectId` (`ID_LEN` = 33 bytes: tag + digest) + byte length `u64 LE`. Level 0 entries are
//! chunks; a level `k > 0` entry is a level `k - 1` node and the bytes it
//! covers.
//!
//! The nodes are cut by content, as the chunks are: a node ends after an
//! entry whose ID matches a bit pattern (1 in `NODE_CUT_ONE_IN`), with at
//! least `NODE_MIN` and at most `LEAF_ENTRIES` entries. So a chunk added or
//! removed near the start of a file changes only the nodes up to the next
//! cut (and their parents), not every node after it. The tree depends only
//! on the chunk sequence, so the key of a file does not depend on the sizes
//! of the writes that made it.
//!
//! `splice` makes the key of an edited content without a full re-chunk. It
//! copies the old chunk entries up to the largest old cut strictly below the
//! first changed byte (a cut depends on the byte at it), cuts again from
//! there, and stops at a new cut at or past the change that is also a usable
//! old cut (not the old end if the size or the tail changes). Where the
//! writer and an old complete node start together, it copies the whole node
//! as one entry. Known zeros are pushed as the zero chunk without a read or
//! a hash (FastCDC cuts zeros at the max chunk size of the store profile).
//! The key is the key of a full write of the same bytes.

use crate::engine::ReadCounts;
use crate::read_out::{Batch, Piece, ReadOut};
use crate::{ChunkStore, Error, ObjectId, Result, DIGEST_LEN, ID_LEN};
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::{Arc, Mutex};
use storage_engine::{FetchClaim, Lookup, Put, SharedChunk, SlotOwner, SlotWait};

/// Most entries in a manifest node (a forced cut).
pub const LEAF_ENTRIES: usize = 4096;

/// Fewest entries in a manifest node before a content cut (the last node of
/// a level can have fewer).
pub const NODE_MIN: usize = 64;

/// A node ends after about one entry in this many (a power of two).
pub const NODE_CUT_ONE_IN: u32 = 512;

/// True if a node may end after an entry with this ID. The digest bytes of
/// an ID are uniform (the tag is not: it is the same for most IDs).
fn is_cut(id: &ObjectId) -> bool {
    let w = u32::from_le_bytes(id.digest()[DIGEST_LEN - 4..].try_into().unwrap());
    w & (NODE_CUT_ONE_IN - 1) == 0
}

/// The engine kind of an SFM1 node. `chunk-store` cannot name
/// `metadata::kinds::K_SFM`, so the number is here, and a test of `metadata`
/// (`the_kind_numbers_are_fixed`) fails when the two differ. It is persisted
/// in the links that the collector follows, so it never changes.
pub const K_SFM: u8 = 1;
/// The engine kind of a chunk (a leaf of a file): no links. Same rule as
/// [`K_SFM`].
pub const K_CHUNK: u8 = 0;

const NODE_MAGIC: &[u8; 4] = b"SFM1";
const ENTRY: usize = ID_LEN + 8;

#[derive(Clone, Copy, Debug)]
struct Entry {
    id: ObjectId,
    len: u64,
}

fn encode_node(level: u8, entries: &[Entry]) -> Vec<u8> {
    let mut b = Vec::with_capacity(9 + entries.len() * ENTRY);
    b.extend_from_slice(NODE_MAGIC);
    b.push(level);
    b.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        b.extend_from_slice(&e.id.0);
        b.extend_from_slice(&e.len.to_le_bytes());
    }
    b
}

struct Node {
    level: u8,
    entries: Vec<Entry>,
    /// Start offset of each entry within the node.
    starts: Vec<u64>,
    len: u64,
}

/// The shape of a node, shared by the file reader and the reference visitor.
fn node_parts(b: &[u8]) -> Option<(u8, &[[u8; ENTRY]])> {
    if b.len() < 9 || &b[..4] != NODE_MAGIC {
        return None;
    }
    let level = b[4];
    let n = u32::from_le_bytes(b[5..9].try_into().unwrap()) as usize;
    if n > LEAF_ENTRIES || b.len() != 9 + n * ENTRY {
        return None;
    }
    Some((level, b[9..].as_chunks::<ENTRY>().0))
}

fn entry_len(e: &[u8; ENTRY]) -> u64 {
    u64::from_le_bytes(e[ID_LEN..].try_into().unwrap())
}

fn decode_node(b: &[u8]) -> Option<Node> {
    let (level, body) = node_parts(b)?;
    let mut entries = Vec::with_capacity(body.len());
    let mut starts = Vec::with_capacity(body.len());
    let mut pos = 0u64;
    for e in body {
        let id = ObjectId(e[..ID_LEN].try_into().unwrap());
        let len = entry_len(e);
        starts.push(pos);
        pos = pos.checked_add(len)?;
        entries.push(Entry { id, len });
    }
    Some(Node { level, entries, starts, len: pos })
}

/// The links of an SFM1 node (the bytes of an object of kind [`K_SFM`]): each
/// entry, with [`K_CHUNK`] at level 0 and [`K_SFM`] above. Total: bytes that
/// are no node are `Corrupt`, and the count of entries is checked against the
/// length before anything is allocated.
pub fn sfm_refs(data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
    let (kind, body) = sfm_link_parts(data)?;
    Ok(body.iter().map(|e| (ObjectId(e[..ID_LEN].try_into().unwrap()), kind)).collect())
}

/// Streams the references directly from a validated SFM1 node. The
/// cumulative length check is the same as in `decode_node`, and completes
/// before any callbacks. No decoded node, offset table or link Vec is needed.
pub fn visit_sfm_refs(
    data: &[u8],
    visit: &mut dyn FnMut(ObjectId, u8) -> storage_engine::Result<()>,
) -> storage_engine::Result<()> {
    let (kind, body) = sfm_link_parts(data)?;
    for e in body {
        visit(ObjectId(e[..ID_LEN].try_into().unwrap()), kind)?;
    }
    Ok(())
}

fn sfm_link_parts(data: &[u8]) -> storage_engine::Result<(u8, &[[u8; ENTRY]])> {
    let bad = || storage_engine::Error::Corrupt("an object of kind 1 is no SFM1 node".into());
    let (level, body) = node_parts(data).ok_or_else(bad)?;
    body.iter().try_fold(0u64, |pos, e| pos.checked_add(entry_len(e))).ok_or_else(bad)?;
    Ok((if level == 0 { K_CHUNK } else { K_SFM }, body))
}

/// The links of the objects that this crate writes: chunks (kind 0, none) and
/// SFM1 nodes (kind [`K_SFM`], see [`sfm_refs`]). It is the default `Refs` of
/// [`crate::Options`], so a front that writes only files needs nothing else.
/// Another kind is `Corrupt`: a front that writes other kinds (the trees of
/// `metadata`) is given the `Refs` that know them.
#[derive(Clone, Copy, Debug, Default)]
pub struct SfmRefs;

impl storage_engine::Refs for SfmRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
        match kind {
            K_CHUNK => Ok(Vec::new()),
            K_SFM => sfm_refs(data),
            _ => Err(storage_engine::Error::Corrupt(format!("kind {kind} is unknown to the Refs of chunk-store"))),
        }
    }

    fn visit_refs(
        &self,
        kind: u8,
        data: &[u8],
        visit: &mut dyn FnMut(ObjectId, u8) -> storage_engine::Result<()>,
    ) -> storage_engine::Result<()> {
        match kind {
            K_CHUNK => Ok(()),
            K_SFM => visit_sfm_refs(data, visit),
            _ => Err(storage_engine::Error::Corrupt(format!("kind {kind} is unknown to the Refs of chunk-store"))),
        }
    }
}

fn load_node(store: &ChunkStore, id: &ObjectId) -> Result<Node> {
    let bytes = store.read(id)?;
    decode_node(&bytes).ok_or_else(|| Error::Corrupt(format!("manifest node {id:?}")))
}

// ── Writer ────────────────────────────────────────────────────────────────────

/// The size of a block of the write buffer of a [`FileWriter`]: 1 MiB, above
/// the mmap threshold of the daemon allocator, so a block that goes is given
/// back at once.
const BLOCK: usize = 1 << 20;

/// Windows above this size are copied into [`WINDOW`], so one copy of this
/// size exists in the whole process. It is the size from which the engine
/// compresses objects one at a time too.
const SHARED_WINDOW_ABOVE: usize = storage_engine::BIG_OBJECT;

/// The scratch of the one big chunk that is cut now. A chunk of a big-chunk
/// profile lies in more than one block, so its bytes are copied to one place
/// for the hash and the store. Eight writers that cut at the same time would
/// hold eight such copies (up to 16 MiB each); this lock lets one of them
/// hold it, so the process has one copy.
///
/// A cut holds the lock for the copy, the cut and one try of the put. It
/// never holds the lock while a put waits for a free upload slot. A cut
/// waits for a free slot before it takes the lock. When its try finds no
/// slot, it lets the lock go, waits outside it, and tries again. A cut that
/// waits holds no copy of its window.
static WINDOW: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Streams file bytes into the store. `clone()` + `finish()` gives the key of
/// the content written so far without ending the stream.
///
/// The bytes that are not cut yet are kept in blocks of 1 MiB. A clone shares
/// the full blocks and copies the last one only (at most 1 MiB), because a
/// write step clones the stream for each write (`SliceFsFilesystem::stream_step`):
/// a copy of the whole buffer made each write cost as much memory as the
/// buffer itself. A chunk is cut as soon as `max` bytes are held, since the
/// first chunk of FastCDC ends within `max` bytes: no later byte can move it.
/// So a stream holds at most `max` + 1 MiB (about 17 MiB at 16 MiB chunks),
/// not 2 x `max`, and the cut chunks are the chunks of the whole data.
#[derive(Clone, Default)]
pub struct FileWriter {
    /// Bytes not yet cut into chunks. Every block but the last has `BLOCK`
    /// bytes. A block is never changed once it is full.
    blocks: VecDeque<Arc<Vec<u8>>>,
    /// Bytes of the first block that are cut already.
    head: usize,
    /// Bytes held in `blocks` after `head` (less than `max` after a write).
    held: usize,
    /// `levels[k]`: entries of the level-k node being filled.
    levels: Vec<Vec<Entry>>,
    len: u64,
    /// The copies of a window into [`WINDOW`] (tests only).
    #[cfg(test)]
    window_copies: Arc<std::sync::atomic::AtomicU64>,
}

impl FileWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes written so far.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Append `data`.
    pub fn write(&mut self, store: &ChunkStore, data: &[u8]) -> Result<()> {
        let max = store.profile().max() as usize;
        // One block at a time, so a cut follows each block and the buffer
        // does not grow with a big write.
        for piece in data.chunks(BLOCK) {
            self.append(piece);
            self.len += piece.len() as u64;
            if self.held >= max {
                self.cut(store, false)?;
            }
        }
        Ok(())
    }

    /// Append `n` zero bytes.
    pub fn write_zeros(&mut self, store: &ChunkStore, mut n: u64) -> Result<()> {
        let zeros = vec![0u8; 1 << 16];
        while n > 0 {
            let k = n.min(zeros.len() as u64) as usize;
            self.write(store, &zeros[..k])?;
            n -= k as u64;
        }
        Ok(())
    }

    /// Put `data` (at most `BLOCK` bytes) at the end of the buffer.
    fn append(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if !matches!(self.blocks.back(), Some(b) if b.len() < BLOCK) {
                self.blocks.push_back(Arc::new(Vec::with_capacity(data.len().min(BLOCK))));
            }
            let Some(last) = self.blocks.back_mut() else { return };
            let take = (BLOCK - last.len()).min(data.len());
            match Arc::get_mut(last) {
                Some(v) => v.extend_from_slice(&data[..take]),
                None => {
                    // Shared with a clone: copy this block (not the others).
                    let mut v = Vec::with_capacity(last.len() + take);
                    v.extend_from_slice(last);
                    v.extend_from_slice(&data[..take]);
                    *last = Arc::new(v);
                }
            }
            self.held += take;
            data = &data[take..];
        }
    }

    /// Forget the first `n` held bytes (they are in the store now).
    fn consume(&mut self, mut n: usize) {
        self.held -= n;
        while n > 0 {
            let Some(b) = self.blocks.front() else { return };
            let left = b.len() - self.head;
            if n >= left {
                n -= left;
                self.blocks.pop_front();
                self.head = 0;
            } else {
                self.head += n;
                n = 0;
            }
        }
        // One partial block holds everything: drop its cut prefix, so the
        // buffer of a small profile does not grow to a block.
        if self.blocks.len() == 1 && self.head > 0 {
            let head = std::mem::take(&mut self.head);
            if let Some(b) = self.blocks.front_mut() {
                match Arc::get_mut(b) {
                    Some(v) => {
                        v.drain(..head);
                    }
                    None => *b = Arc::new(b[head..].to_vec()),
                }
            }
        }
    }

    /// Copy the first `n` held bytes into `out`.
    fn copy_front(&self, out: &mut Vec<u8>, n: usize) {
        out.clear();
        let mut skip = self.head;
        for b in &self.blocks {
            if out.len() >= n {
                break;
            }
            let part = &b[skip..];
            out.extend_from_slice(&part[..part.len().min(n - out.len())]);
            skip = 0;
        }
    }

    /// Store the chunks that are final. A chunk is final when `max` bytes are
    /// held from its start (or `all`: the data ends here). The last chunk of
    /// the held bytes can still move, so without `all` it stays held.
    fn cut(&mut self, store: &ChunkStore, all: bool) -> Result<()> {
        let profile = store.profile();
        let max = profile.max() as usize;
        while self.held > 0 && (all || self.held >= max) {
            let want = self.held.min(max);
            let first = self.blocks.front().map_or(0, |b| b.len() - self.head);
            if first >= 128 << 10 && max <= 256 << 10 && storage_engine::tasks::enabled() {
                // Only complete FastCDC windows from one immutable block.
                // Cross-block and final short windows keep the serial path.
                let block = &self.blocks[0];
                let mut at = self.head;
                let mut ranges = Vec::with_capacity(32);
                while ranges.len() < 32 && at + max <= block.len() && at + max - self.head <= 512 << 10 {
                    let n = profile.first_len(&block[at..at + max]);
                    ranges.push(at..at + n);
                    at += n;
                }
                if ranges.len() >= 2 {
                    let ids = store.put_chunks(block.clone(), &ranges)?;
                    for (id, r) in ids.into_iter().zip(ranges) {
                        self.consume(r.len());
                        self.push(store, 0, Entry { id, len: r.len() as u64 })?;
                    }
                    continue;
                }
            }
            let (id, n) = if first >= want {
                // The window is in the first block: no copy.
                let win = &self.blocks[0][self.head..self.head + want];
                let n = profile.first_len(win);
                (store.put(&win[..n])?, n)
            } else if want <= SHARED_WINDOW_ABOVE {
                let mut win = Vec::with_capacity(want);
                self.copy_front(&mut win, want);
                let n = profile.first_len(&win);
                (store.put(&win[..n])?, n)
            } else {
                // One wait for the whole cut step: the stall and the
                // hand-back count from its first turn.
                let mut wait = SlotWait::default();
                // A big chunk is a large object on each big-chunk profile.
                let mut large = true;
                loop {
                    // No copy, hash or compression while the slots are full.
                    store.wait_slot_free(large, &mut wait)?;
                    // Read before the try: an event after it ends the wait below.
                    let seen = store.slot_events()?;
                    let mut win = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
                    #[cfg(test)]
                    self.window_copies.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    self.copy_front(&mut win, want);
                    let n = profile.first_len(&win);
                    match store.try_put(&win[..n])? {
                        Put::Stored(id) => break (id, n),
                        Put::NoSlot { large: kind } => {
                            // Never wait for a slot with the window held.
                            drop(win);
                            large = kind;
                            store.wait_slot_event(seen, kind, &mut wait)?;
                        }
                    }
                }
            };
            self.consume(n);
            self.push(store, 0, Entry { id, len: n as u64 })?;
        }
        Ok(())
    }

    fn push(&mut self, store: &ChunkStore, level: usize, e: Entry) -> Result<()> {
        if self.levels.len() <= level {
            self.levels.resize_with(level + 1, Vec::new);
        }
        self.levels[level].push(e);
        let n = self.levels[level].len();
        if n == LEAF_ENTRIES || (n >= NODE_MIN && is_cut(&e.id)) {
            let entries = std::mem::take(&mut self.levels[level]);
            let node = self.put_node(store, level, &entries)?;
            self.push(store, level + 1, node)?;
        }
        Ok(())
    }

    /// Push an entry that is already in the store: a chunk at level 0, or a
    /// whole node at a higher level (for `splice`; `buf` must be empty).
    fn push_entry(&mut self, store: &ChunkStore, level: usize, e: Entry) -> Result<()> {
        debug_assert!(self.held == 0);
        self.len += e.len;
        self.push(store, level, e)
    }

    /// Append the chunk `id` of `len` bytes, which is in the store already,
    /// as one level-0 entry: its bytes are not read, hashed or cut again. The
    /// bytes written before it are cut first (their last chunk ends here), so
    /// the chunks that are written before keep their cut. A tar view uses it
    /// to name the chunks of the files that it holds (D-1 of Phase 49).
    pub fn push_chunk(&mut self, store: &ChunkStore, id: ObjectId, len: u64) -> Result<()> {
        self.cut(store, true)?;
        self.push_entry(store, 0, Entry { id, len })
    }

    fn put_node(&self, store: &ChunkStore, level: usize, entries: &[Entry]) -> Result<Entry> {
        let id = store.put_kind(K_SFM, &encode_node(level as u8, entries))?;
        Ok(Entry { id, len: entries.iter().map(|e| e.len).sum() })
    }

    /// End the stream and return the key of the content (the root node).
    pub fn finish(mut self, store: &ChunkStore) -> Result<ObjectId> {
        self.cut(store, true)?;
        if self.levels.is_empty() {
            self.levels.push(Vec::new());
        }
        let mut k = 0;
        loop {
            let higher = self.levels[k + 1..].iter().any(|l| !l.is_empty());
            if !higher {
                // The top: one node of the level below is the root itself.
                if k > 0 && self.levels[k].len() == 1 {
                    return Ok(self.levels[k][0].id);
                }
                let entries = std::mem::take(&mut self.levels[k]);
                return Ok(self.put_node(store, k, &entries)?.id);
            }
            if !self.levels[k].is_empty() {
                let entries = std::mem::take(&mut self.levels[k]);
                let node = self.put_node(store, k, &entries)?;
                self.levels[k + 1].push(node);
            }
            k += 1;
        }
    }
}

// ── Reader ────────────────────────────────────────────────────────────────────

/// Reads byte ranges of one file content. Keeps the path of nodes to the
/// last leaf and a few nodes in memory, so sequential reads do not load them
/// again.
///
/// The reader has one decoded-chunk slot: an owner of the slots of the
/// store buffers (`ChunkStore::buffers().slots()`). It keeps the last few
/// checked chunks that are larger than a READ, so the next READs inside
/// them use their bytes with no fetch, no hash and no copy. The forks of the
/// reader share this slot. The bytes of all slots stay under the one cap of
/// the store buffers, so the memory of a reader is bounded and does not grow
/// with the file size. `Buffers::none()` (the key `pools = false`) keeps
/// the slot too; only buffers with a slot cap of 0 keep nothing in a slot.
pub struct FileReader {
    root: Arc<Node>,
    key: ObjectId,
    nodes: HashMap<ObjectId, Arc<Node>>,
    /// The leaf cursor: the nodes from the root to the leaf of the last
    /// READ, each with the offset of its first byte in the content.
    path: Vec<(Arc<Node>, u64)>,
    /// The decoded-chunk slot, shared with the forks of this reader.
    slot: Arc<SlotOwner>,
    /// Nodes loaded from the store (cache misses).
    loads: u64,
}

const NODE_CACHE: usize = 16;

/// [`FileReader::read`] reads in windows of this many bytes, so one batch
/// of a whole-file read holds at most what one [`FileReader::read_into`] of
/// this size holds.
const READ_WINDOW: usize = 1 << 20;

impl FileReader {
    /// Open the content `key`, with a slot of its own.
    pub fn open(store: &ChunkStore, key: ObjectId) -> Result<Self> {
        let root = Arc::new(load_node(store, &key)?);
        let slot = Arc::new(store.buffers().slots().owner());
        Ok(FileReader { root, key, nodes: HashMap::new(), path: Vec::new(), slot, loads: 0 })
    }

    /// Open the content `key` with the slot `slot` (for a caller that keeps
    /// one slot for a file across readers: slicefs keeps one for each
    /// inode). No slot of its own is made.
    pub fn open_with_slot(store: &ChunkStore, key: ObjectId, slot: Arc<SlotOwner>) -> Result<Self> {
        let root = Arc::new(load_node(store, &key)?);
        Ok(FileReader { root, key, nodes: HashMap::new(), path: Vec::new(), slot, loads: 0 })
    }

    /// This reader with the slot `slot` in place of its own: for a caller
    /// that keeps one slot for a file across readers (slicefs keeps one for
    /// each inode). The old slot of the reader drops when no fork holds it.
    pub fn with_slot(mut self, slot: Arc<SlotOwner>) -> Self {
        self.slot = slot;
        self
    }

    /// The decoded-chunk slot of this reader (and of its forks).
    pub fn slot(&self) -> &Arc<SlotOwner> {
        &self.slot
    }

    /// The key this reader reads.
    pub fn key(&self) -> ObjectId {
        self.key
    }

    /// Content length.
    pub fn len(&self) -> u64 {
        self.root.len
    }

    pub fn is_empty(&self) -> bool {
        self.root.len == 0
    }

    /// A reader for a READ that runs while another READ holds this reader:
    /// the same content, cursor path and node cache (clones of `Arc`s), so
    /// its READ loads no node again, and the same slot. The fork and its
    /// reader share one slot entry: a second READ in flight on one file uses
    /// the checked bytes of the slot with no lock of the first reader, and a
    /// chunk that the fork fetches is in the slot for the reader too.
    pub fn fork(&self) -> FileReader {
        FileReader {
            root: Arc::clone(&self.root),
            key: self.key,
            nodes: self.nodes.clone(),
            path: self.path.clone(),
            slot: Arc::clone(&self.slot),
            loads: self.loads,
        }
    }

    fn node(&mut self, store: &ChunkStore, id: &ObjectId) -> Result<Arc<Node>> {
        if let Some(n) = self.nodes.get(id) {
            return Ok(Arc::clone(n));
        }
        if self.nodes.len() >= NODE_CACHE {
            self.nodes.clear();
        }
        let n = Arc::new(load_node(store, id)?);
        self.loads += 1;
        self.nodes.insert(*id, Arc::clone(&n));
        Ok(n)
    }

    /// Moves the cursor to the leaf that holds `pos` (below the length):
    /// up while `pos` is outside the node, then down.
    fn seek(&mut self, store: &ChunkStore, pos: u64) -> Result<()> {
        while let Some((n, base)) = self.path.last() {
            if pos >= *base && pos - base < n.len {
                break;
            }
            self.path.pop();
        }
        if self.path.is_empty() {
            self.path.push((Arc::clone(&self.root), 0));
        }
        loop {
            let (node, base) = self.path.last().cloned().expect("the path has the root");
            if node.level == 0 {
                return Ok(());
            }
            let i = node.starts.partition_point(|&s| s <= pos - base) - 1;
            let e = node.entries[i];
            let child = self.node(store, &e.id)?;
            // The tree may come from a peer: a child must hold exactly the
            // bytes its parent's entry says, one level lower. Else a read
            // could slice out of range or stop making progress.
            if child.len != e.len || child.level.checked_add(1) != Some(node.level) {
                return Err(Error::Corrupt(format!(
                    "manifest node {:?}: level {} with {} bytes under a level-{} entry of {} bytes",
                    e.id, child.level, child.len, node.level, e.len
                )));
            }
            self.path.push((child, base + node.starts[i]));
        }
    }

    /// Up to `size` bytes from `offset` (fewer at the end of the content), as
    /// slices of pooled buffers. One READ is one walk of the cursor and one
    /// batched fetch of its chunks (`ChunkStore::read_many_into`, near
    /// chunks of one pack in one read of at most the request plus one max
    /// chunk). Zero chunks come from the zero run of the store with no
    /// fetch.
    ///
    /// The slot is only for a chunk larger than `size`: such a chunk is
    /// looked up in the slot once, and every other chunk goes into the batch
    /// with no lookup. When another READ of the slot (a fork on another
    /// worker) fetches that chunk now, the lookup waits for that fetch, in
    /// place of a second fetch ([`SlotOwner::lookup`]). A slot hit is a slice of the shared buffer of the slot
    /// with no fetch, no hash and no copy: its bytes passed the check when
    /// they were fetched, and memory is trusted; each fetch from a pack is
    /// checked. Each fetched chunk larger than `size` goes into the slot (a
    /// share of its buffer, not a copy).
    ///
    /// The bytes that the batch reads and holds are the stored bytes of the
    /// chunks the READ needs plus at most `read_gap` (64 KiB) between them,
    /// whatever the layout of the packs, and the decoded bytes of compressed
    /// chunks. The chunks the READ needs are the request plus up to two
    /// chunks (the chunks that it starts and ends inside), less the chunks
    /// in the slot. This holds with no bad read and no moved pack. The
    /// caller bounds `size`.
    pub fn read_into(&mut self, store: &ChunkStore, offset: u64, size: usize) -> Result<ReadOut> {
        let end = self.len().min(offset.saturating_add(size as u64));
        if offset >= end {
            return Ok(ReadOut::empty());
        }
        let loads = self.loads;
        let (zids, zeros) = store.zero_chunk();
        let mut pieces = Vec::new();
        // The chunks to fetch and their lengths in the manifest.
        let (mut ids, mut lens) = (Vec::new(), Vec::new());
        // The slot hits of this READ (a fork can change the slot between
        // two of them).
        let mut hits: Vec<SharedChunk> = Vec::new();
        // The fetches that this READ claimed: other READs of the slot that
        // miss these chunks wait for them. They drop after the puts, or on
        // an error return.
        let mut claims: Vec<FetchClaim> = Vec::new();
        let mut pos = offset;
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
                // True: the piece needs no fetch (a zero run or a slot hit).
                let served = if e.len == zeros.len() as u64 && zids.contains(&e.id) {
                    pieces.push(Piece::Zero(from..to));
                    true
                } else if e.len > size as u64 || (from > 0 && pos == offset) {
                    // A chunk larger than the READ, or the chunk that the
                    // READ starts inside (the last READ ended in it and kept
                    // it). A READ that holds a claim does not wait for
                    // another fetch: two READs could each wait for the other.
                    match self.slot.lookup(&e.id, claims.is_empty()) {
                        Lookup::Hit(c) if c.len() as u64 != e.len => {
                            return Err(Error::Corrupt(format!("chunk {:?}: {} bytes, manifest says {}", e.id, c.len(), e.len)));
                        }
                        Lookup::Hit(c) => {
                            pieces.push(Piece::Slot(hits.len(), from..to));
                            hits.push(c);
                            true
                        }
                        Lookup::Miss(claim) => {
                            claims.extend(claim);
                            false
                        }
                    }
                } else {
                    false
                };
                if !served {
                    pieces.push(Piece::Part(ids.len(), from..to));
                    ids.push(e.id);
                    lens.push(e.len);
                }
                pos = start + to as u64;
            }
        }
        let mut counts = ReadCounts { reads: 1, decodes: ids.len() as u64, ..ReadCounts::default() };
        let batch = if ids.is_empty() {
            None
        } else {
            let limit = (end - offset).saturating_add(store.profile().max() as u64);
            let f = store.read_many_into(&ids, limit)?;
            for (k, (id, len)) in ids.iter().zip(&lens).enumerate() {
                let n = f.bytes(k).len();
                if n as u64 != *len {
                    return Err(Error::Corrupt(format!("chunk {id:?}: {n} bytes, manifest says {len}")));
                }
            }
            counts.preads = f.preads();
            counts.extent_bytes = f.extent_bytes();
            counts.decoded_bytes = f.decoded_bytes();
            Some(Batch::new(f))
        };
        // Each fetched chunk larger than the READ goes into the slot (at most
        // two: the chunks that the READ starts and ends in), in the order of
        // the file: its checked range of a shared buffer of the batch. A READ
        // can come after the READs of the next chunks, so the slot keeps a
        // few chunks, not only the last one.
        let mut slot_copy = 0;
        if let Some(b) = &batch {
            for k in (0..ids.len()).filter(|&k| lens[k] > size as u64) {
                self.slot.put(ids[k], b.chunk(k));
            }
            // The READ ends inside a fetched chunk that is not larger than
            // the READ: the next READ starts in it, so the slot keeps a copy
            // of its bytes in a buffer of their size (a small chunk of the
            // default profile, at most 32 KiB; the class buffer of the whole
            // batch would hold far more), as Phase 54 kept it. Then a
            // sequential read fetches each chunk once.
            if let Some(Piece::Part(k, r)) = pieces.last() {
                if (r.end as u64) < lens[*k] && lens[*k] <= size as u64 {
                    let copy = store.buffers().copy_exact(b.chunk(*k).bytes());
                    slot_copy = copy.len() as u64;
                    self.slot.put(ids[*k], SharedChunk::new(Arc::new(copy), 0..lens[*k] as usize));
                }
            }
            // The READs that wait for a claimed chunk get it from the claim,
            // also when the slots did not keep it.
            for c in &mut claims {
                if let Some(k) = ids.iter().position(|id| id == c.id()) {
                    c.publish(b.chunk(k));
                }
            }
        }
        drop(claims);
        let out = ReadOut::assemble(&pieces, zeros, &hits, batch, &store.buffers());
        counts.copied_bytes = out.own_len() as u64 + slot_copy;
        counts.node_loads = self.loads - loads;
        store.note_read(&counts);
        Ok(out)
    }

    /// Up to `size` bytes from `offset` (fewer at the end of the content), in
    /// one `Vec`: [`FileReader::read_into`] in windows of at most 1 MiB.
    pub fn read(&mut self, store: &ChunkStore, offset: u64, size: usize) -> Result<Vec<u8>> {
        let end = self.len().min(offset.saturating_add(size as u64));
        let mut out = Vec::with_capacity(end.saturating_sub(offset) as usize);
        let mut pos = offset;
        while pos < end {
            let n = ((end - pos) as usize).min(READ_WINDOW);
            self.read_into(store, pos, n)?.append_to(&mut out);
            pos += n as u64;
        }
        Ok(out)
    }
}

/// Every object of the content `key`: its nodes and its chunks (for GC).
pub fn file_objects(store: &ChunkStore, key: ObjectId) -> Result<Vec<ObjectId>> {
    let mut out = Vec::new();
    for_each_file_object(store, key, |id| out.push(id))?;
    Ok(out)
}

/// Calls `f` with every object of the content `key` (its nodes and its
/// chunks), without a list of them: RAM is one path of nodes and the
/// pending siblings (depth x fan-out), not the file size. An object can
/// come more than once.
pub fn for_each_file_object(store: &ChunkStore, key: ObjectId, mut f: impl FnMut(ObjectId)) -> Result<()> {
    f(key);
    let mut todo = vec![key];
    while let Some(id) = todo.pop() {
        let node = load_node(store, &id)?;
        for e in &node.entries {
            f(e.id);
            if node.level > 0 {
                todo.push(e.id);
            }
        }
    }
    Ok(())
}

/// Calls `f` with each level-0 entry of the content `key` (a chunk ID and its
/// length), in the order of the bytes. RAM is one path of nodes (depth x one
/// node), not the file size.
pub fn for_each_entry(store: &ChunkStore, key: ObjectId, mut f: impl FnMut(ObjectId, u64)) -> Result<()> {
    // The path from the root: each node and the index of its next entry.
    let mut path: Vec<(Node, usize)> = vec![(load_node(store, &key)?, 0)];
    while let Some((node, next)) = path.last_mut() {
        let Some(e) = node.entries.get(*next).copied() else {
            path.pop();
            continue;
        };
        *next += 1;
        let level = node.level;
        if level == 0 {
            f(e.id, e.len);
            continue;
        }
        // Each step goes one level down, so a crafted tree cannot loop.
        let child = load_node(store, &e.id)?;
        if child.level.checked_add(1) != Some(level) || child.len != e.len {
            return Err(Error::Corrupt(format!("manifest node {:?}: not a child of level {} and {} bytes", e.id, level - 1, e.len)));
        }
        path.push((child, 0));
    }
    Ok(())
}

// ── Splice ────────────────────────────────────────────────────────────────────

/// The new content of a `splice`.
pub trait SpliceSource {
    /// Exactly `len` bytes of the new content at `offset`.
    fn read(&mut self, offset: u64, len: usize) -> Result<Vec<u8>>;
}

/// What a `splice` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpliceStats {
    /// Bytes of the chunks that the re-chunk cut with FastCDC.
    pub rechunked: u64,
    /// Old chunk entries copied one by one.
    pub reused_entries: u64,
    /// Whole old nodes copied as one entry.
    pub reused_nodes: u64,
    /// Zero chunks pushed without a read or a hash.
    pub zero_runs: u64,
    /// Old manifest nodes the walk loaded.
    pub nodes_loaded: u64,
}

/// Walks the level-0 entries of a tree in order. Holds one node per level:
/// `path[0]` is the root, the last frame is a leaf. Empty at the end.
#[derive(Clone)]
struct Cursor {
    path: Vec<(Arc<Node>, usize)>,
    /// Start offset of the current entry (the content length at the end).
    off: u64,
    /// Nodes loaded so far (for `SpliceStats::nodes_loaded`).
    loads: u64,
}

impl Cursor {
    fn new(store: &ChunkStore, root: Node) -> Result<Self> {
        let mut c = Cursor { path: vec![(Arc::new(root), 0)], off: 0, loads: 1 };
        if c.path[0].0.entries.is_empty() {
            c.path.clear();
        } else {
            c.descend(store)?;
        }
        Ok(c)
    }

    fn at_end(&self) -> bool {
        self.path.is_empty()
    }

    /// The current level-0 entry (not at the end).
    fn entry(&self) -> Entry {
        let (n, i) = self.path.last().unwrap();
        n.entries[*i]
    }

    /// Load the first entries from the last frame down to level 0. The tree
    /// may come from a peer: the same checks as `FileReader::read`.
    fn descend(&mut self, store: &ChunkStore) -> Result<()> {
        loop {
            let (node, i) = self.path.last().unwrap();
            let e = node.entries[*i];
            if e.len == 0 {
                return Err(Error::Corrupt(format!("manifest entry {:?} of 0 bytes", e.id)));
            }
            if node.level == 0 {
                return Ok(());
            }
            let child = load_node(store, &e.id)?;
            self.loads += 1;
            if child.len != e.len || child.level.checked_add(1) != Some(node.level) {
                return Err(Error::Corrupt(format!(
                    "manifest node {:?}: level {} with {} bytes under a level-{} entry of {} bytes",
                    e.id, child.level, child.len, node.level, e.len
                )));
            }
            self.path.push((Arc::new(child), 0));
        }
    }

    /// Move past the current entry of frame `j` (with all it covers).
    fn step(&mut self, store: &ChunkStore, j: usize) -> Result<()> {
        let (n, i) = &self.path[j];
        self.off += n.entries[*i].len;
        self.path.truncate(j + 1);
        loop {
            let Some((n, i)) = self.path.last_mut() else { return Ok(()) };
            *i += 1;
            if *i < n.entries.len() {
                break;
            }
            self.path.pop();
        }
        self.descend(store)
    }

    /// Move past the current entry of frame `j` like `step`, then push the
    /// old nodes that follow whole, without loading them, while each is
    /// complete, ends before `limit` and the writer has no pending entries at
    /// its level or below. Then descend to the next entry as `step` does.
    ///
    /// A node is complete when it is not on the right spine of the tree: the
    /// writer closes every other node at a node cut, and a node is closed
    /// only after its children are, so the entries of a node, but the last
    /// one of a node on the right spine, are complete nodes. `step` loaded
    /// the first leaf under each such sibling only to see that; on a big file
    /// that was hundreds of node loads per small splice (#108). (A tree that
    /// breaks this rule, from a peer, still gives the right bytes; only its
    /// key may differ from a full write.)
    fn step_over_whole(&mut self, store: &ChunkStore, j: usize, w: &mut FileWriter, limit: u64, st: &mut SpliceStats) -> Result<()> {
        let (n, i) = &self.path[j];
        self.off += n.entries[*i].len;
        self.path.truncate(j + 1);
        loop {
            let Some((n, i)) = self.path.last_mut() else { return Ok(()) };
            *i += 1;
            if *i >= n.entries.len() {
                self.path.pop();
                continue;
            }
            let (node, i) = self.path.last().unwrap();
            let level = node.level as usize;
            if level == 0 {
                break;
            }
            let e = node.entries[*i];
            let complete = self.path.iter().any(|(n, i)| *i + 1 < n.entries.len());
            if complete && self.off + e.len < limit && w.levels.iter().take(level).all(|l| l.is_empty()) {
                w.push_entry(store, level, e)?;
                st.reused_nodes += 1;
                self.off += e.len;
                continue;
            }
            break;
        }
        self.descend(store)
    }

    /// Move to the next level-0 entry.
    fn next(&mut self, store: &ChunkStore) -> Result<()> {
        self.step(store, self.path.len() - 1)
    }

    /// The highest old node that starts at the cursor, is complete, and ends
    /// before `limit`, while the writer has no pending entries at its level
    /// or below: `(frame, entry of the node in its parent)`. A complete node
    /// ends where the node cut rule cuts (a partial node of the right spine
    /// does not), so pushing its entries one by one would make this node.
    fn reusable_node(&self, w: &FileWriter, limit: u64) -> Option<(usize, Entry)> {
        let d = self.path.len().checked_sub(1)?;
        let mut first = d + 1;
        while first > 0 && self.path[first - 1].1 == 0 {
            first -= 1;
        }
        for f in first.max(1)..=d {
            let node = &self.path[f].0;
            let (parent, i) = &self.path[f - 1];
            let pe = parent.entries[*i];
            let k = node.level as usize;
            let n = node.entries.len();
            let complete = n == LEAF_ENTRIES || (n >= NODE_MIN && is_cut(&node.entries[n - 1].id));
            if complete && self.off + pe.len < limit && w.levels.iter().take(k + 1).all(|l| l.is_empty()) {
                return Some((f, pe));
            }
        }
        None
    }

    /// Move to the entry that holds offset `x` (forward only; at the end if
    /// `x` is past the content).
    fn advance_to(&mut self, store: &ChunkStore, x: u64) -> Result<()> {
        while !self.at_end() && self.off + self.entry().len <= x {
            self.next(store)?;
        }
        Ok(())
    }
}

/// After a new cut at `e`: take in every region that starts at or before
/// `e`, then true if the re-chunk can stop at `e` (past the regions, at a
/// usable old cut).
fn resync_at(
    store: &ChunkStore,
    cur: &mut Cursor,
    regions: &[Range<u64>],
    ri: &mut usize,
    end: &mut u64,
    e: u64,
    usable: &dyn Fn(u64) -> bool,
) -> Result<bool> {
    cur.advance_to(store, e)?;
    while *ri < regions.len() && regions[*ri].start <= e {
        *end = (*end).max(regions[*ri].end);
        *ri += 1;
    }
    Ok(e >= *end && usable(e) && cur.off == e)
}

/// True if the new bytes `[s, s + max)` (`max`: the max chunk size of the
/// store profile) are known zeros: outside every
/// changed range, and below `keep` covered by old zero chunks (the cursor
/// holds `s`). An old zero chunk may start before `s`.
fn known_zero(store: &ChunkStore, cur: &Cursor, ext: &[Range<u64>], ci: &mut usize, keep: u64, s: u64) -> Result<bool> {
    let e = s + store.profile().max() as u64;
    while *ci < ext.len() && ext[*ci].end <= s {
        *ci += 1;
    }
    if ext.get(*ci).is_some_and(|c| c.start < e) {
        return Ok(false);
    }
    let old_end = e.min(keep);
    if s < old_end {
        let (zids, _) = store.zero_chunk();
        let mut c = cur.clone();
        while c.off < old_end {
            if c.at_end() {
                return Ok(false);
            }
            let x = c.entry();
            if x.len != store.profile().max() as u64 || !zids.contains(&x.id) {
                return Ok(false);
            }
            c.next(store)?;
        }
    }
    Ok(true)
}

fn invalid(what: String) -> Error {
    Error::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, what))
}

/// Copy old entries from the cursor while they end before `limit`: whole
/// old nodes where it can, else one chunk entry at a time.
fn copy_old(store: &ChunkStore, cur: &mut Cursor, w: &mut FileWriter, limit: u64, st: &mut SpliceStats) -> Result<()> {
    while !cur.at_end() {
        if let Some((f, pe)) = cur.reusable_node(w, limit) {
            let level = cur.path[f].0.level as usize + 1;
            w.push_entry(store, level, pe)?;
            st.reused_nodes += 1;
            cur.step_over_whole(store, f - 1, w, limit, st)?;
            continue;
        }
        let e = cur.entry();
        if cur.off + e.len >= limit {
            break;
        }
        w.push_entry(store, 0, e)?;
        st.reused_entries += 1;
        cur.next(store)?;
    }
    Ok(())
}

/// The key of new content made from the content `base` (`None`: empty) by an
/// edit, without a full re-chunk. Byte `x < new_len` of the new content is
/// the byte of `src` if `x` is in a `changed` range, else the base byte if
/// `x < keep`, else zero. `changed` is sorted, without overlaps, inside
/// `[0, new_len)`; `keep` is at most the base length and `new_len`.
///
/// Only the chunks near the changed bytes are cut again: from the largest
/// old cut strictly below the first changed byte (a cut at a byte depends on
/// that byte) to a new cut at or past the change that is also a usable old
/// cut. The old cut at the end of the base is usable only if the size and
/// the tail stay. The key is the key of a `FileWriter` that writes all the
/// new bytes. Memory is a few chunks plus one node per tree level.
pub fn splice(
    store: &ChunkStore,
    base: Option<ObjectId>,
    keep: u64,
    changed: &[Range<u64>],
    new_len: u64,
    src: &mut dyn SpliceSource,
) -> Result<(ObjectId, SpliceStats)> {
    let mut cur = match base {
        Some(id) => Cursor::new(store, load_node(store, &id)?)?,
        None => Cursor { path: Vec::new(), off: 0, loads: 0 },
    };
    let base_len = match &cur.path.first() {
        Some((root, _)) => root.len,
        None => 0,
    };
    if keep > base_len || keep > new_len {
        return Err(invalid(format!("splice: keep {keep} past base {base_len} or new length {new_len}")));
    }
    let mut ext: Vec<Range<u64>> = Vec::new();
    for c in changed {
        if c.start > c.end || c.end > new_len || ext.last().is_some_and(|p| c.start < p.end) {
            return Err(invalid(format!("splice: bad changed range {c:?} (new length {new_len})")));
        }
        if !c.is_empty() {
            ext.push(c.clone());
        }
    }
    // The tail [keep, new_len) changes when the size or the old tail changes:
    // the old last chunk ended at the old end, not at a content cut.
    let tail = new_len != base_len || keep < base_len;
    let mut regions: Vec<Range<u64>> = Vec::new();
    for c in &ext {
        if tail && c.start >= keep {
            break;
        }
        regions.push(c.clone());
    }
    if tail {
        match regions.last_mut() {
            Some(l) if l.end >= keep => l.end = new_len,
            _ => regions.push(keep..new_len),
        }
    }
    let usable = |e: u64| e < keep || (e == base_len && !tail);

    let mut w = FileWriter::new();
    let mut st = SpliceStats::default();
    let mut ri = 0;
    let max = store.profile().max() as usize;
    let zeros = &store.zero_chunk().1;
    let mut zero_id = None;
    // First changed range that ends after the current chunk start.
    let mut ci = 0;
    loop {
        let limit = regions.get(ri).map_or(u64::MAX, |r| r.start);
        copy_old(store, &mut cur, &mut w, limit, &mut st)?;
        if ri == regions.len() {
            break;
        }
        // Re-chunk from the old cut before the region.
        let mut end = regions[ri].end;
        ri += 1;
        let mut start = cur.off;
        let mut buf: Vec<u8> = Vec::new();
        let mut resynced = false;
        // Read-ahead past the region: the average chunk size of the store
        // profile, doubled after each step
        // past the region that does not resync (a long run, for example on
        // repeating data, then reads big pieces again).
        let mut step = store.profile().avg() as u64;
        while start < new_len {
            // Zero shortcut: FastCDC cuts `max` zeros into one chunk, so
            // known zeros need no read and no hash.
            if start + max as u64 <= new_len && known_zero(store, &cur, &ext, &mut ci, keep, start)? {
                let id = match zero_id {
                    Some(id) => id,
                    // A full write puts the zero chunk: put it once.
                    None => *zero_id.insert(store.put(zeros)?),
                };
                w.push_entry(store, 0, Entry { id, len: max as u64 })?;
                st.zero_runs += 1;
                buf.drain(..buf.len().min(max));
                start += max as u64;
                if resync_at(store, &mut cur, &regions, &mut ri, &mut end, start, &usable)? {
                    resynced = true;
                    break;
                }
                continue;
            }
            let at = start + buf.len() as u64;
            if at < new_len {
                // Every byte up to the end of the region is cut again, so
                // read it in big pieces. Past it, the re-chunk can stop at
                // any old cut, so read only `step` more: a fixed read-ahead
                // of 2 * max read about three times the bytes it cut.
                let want = end.saturating_sub(at) + step;
                let n = want.min((2 * max - buf.len()) as u64).min(new_len - at) as usize;
                let piece = src.read(at, n)?;
                if piece.len() != n {
                    return Err(Error::Io(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        format!("splice source: {} bytes at {at}, asked {n}", piece.len()),
                    )));
                }
                buf.extend_from_slice(&piece);
            }
            let all = start + buf.len() as u64 == new_len;
            let ranges = store.profile().ranges(&buf);
            let n = if all { ranges.len() } else { ranges.len().saturating_sub(1) };
            let mut used = 0;
            for r in &ranges[..n] {
                let id = store.put(&buf[r.clone()])?;
                w.push_entry(store, 0, Entry { id, len: r.len() as u64 })?;
                st.rechunked += r.len() as u64;
                used = r.end;
                if resync_at(store, &mut cur, &regions, &mut ri, &mut end, start + r.end as u64, &usable)? {
                    resynced = true;
                    break;
                }
            }
            if resynced {
                break;
            }
            buf.drain(..used);
            start += used as u64;
            if start >= end {
                step = (step * 2).min(2 * max as u64);
            }
        }
        if !resynced {
            break;
        }
    }
    st.nodes_loaded = cur.loads;
    Ok((w.finish(store)?, st))
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init, reason = "one changed range is a list of one")]
mod tests {
    use super::*;
    use storage::mem_shared::MemShared;
    use crate::{chunk_ranges, Blake3_256, ChunkProfile, ObjectHasher, Options, CHUNK_MAX};

    /// A manifest of `entries` (fake chunks: only the nodes are stored).
    fn build(s: &ChunkStore, entries: &[Entry]) -> ObjectId {
        let mut w = FileWriter::default();
        for e in entries {
            w.push(s, 0, *e).unwrap();
        }
        w.finish(s).unwrap()
    }

    // A crafted tree (for example from a peer) must give an error, never a
    // panic: a child whose length differs from the parent's entry, an empty
    // child, or a child at the wrong level.
    #[test]
    fn a_malformed_tree_is_an_error_not_a_panic() {
        let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options::default()).unwrap();
        let chunk = s.put(&[7u8; 50]).unwrap();
        let e = |id, len| Entry { id, len };
        let leaf = s.put(&encode_node(0, &[e(chunk, 50)])).unwrap();
        let empty = s.put(&encode_node(0, &[])).unwrap();
        let wrong_level = s.put(&encode_node(2, &[e(chunk, 50)])).unwrap();
        for (what, child, claim) in [("longer claim", leaf, 100), ("empty child", empty, 10), ("wrong level", wrong_level, 50)] {
            let root = s.put(&encode_node(1, &[e(child, claim)])).unwrap();
            let mut r = FileReader::open(&s, root).unwrap();
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.read(&s, 0, claim as usize)));
            assert!(matches!(got, Ok(Err(Error::Corrupt(_)))), "{what}: {got:?}");
        }
        // A good tree still reads.
        let root = s.put(&encode_node(1, &[e(leaf, 50)])).unwrap();
        assert_eq!(FileReader::open(&s, root).unwrap().read(&s, 10, 100).unwrap(), vec![7u8; 40]);
    }

    /// The objects of `new` that `old` does not have: the new objects of an edit.
    /// (The front does not tell a new object from a dedup hit, so this walks
    /// both trees.)
    fn new_objects(s: &ChunkStore, old: ObjectId, new: ObjectId) -> usize {
        let before: std::collections::HashSet<ObjectId> = file_objects(s, old).unwrap().into_iter().collect();
        let after: std::collections::HashSet<ObjectId> = file_objects(s, new).unwrap().into_iter().collect();
        after.difference(&before).count()
    }

    /// A `Refs` with no links: for the tests that name fake chunks, which no
    /// store has, so the engine could not pin them.
    struct NoLinks;

    impl storage_engine::Refs for NoLinks {
        fn refs(&self, _kind: u8, _data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
            Ok(Vec::new())
        }
    }

    /// A store whose nodes record no links (see [`NoLinks`]).
    fn fake_store() -> ChunkStore {
        let opts = Options { zstd_level: 0, refs: Some(Arc::new(NoLinks)), ..Options::default() };
        ChunkStore::on_mem(Arc::new(MemShared::new()), opts).unwrap()
    }

    fn fake(n: u32) -> Vec<Entry> {
        (0..n).map(|i| Entry { id: Blake3_256.id(&i.to_le_bytes()), len: 8192 }).collect()
    }

    /// A chunk added or removed at the start changes only a few nodes, not
    /// every node after it (about 200,000 chunks: a 1.6 GB file).
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_shift_at_the_start_changes_few_nodes() {
        let s = fake_store();
        let base = fake(200_000);
        let old = build(&s, &base);
        let nodes = file_objects(&s, old).unwrap().len() - base.len();
        assert!(nodes > 300, "{nodes} nodes");

        let mut ins = vec![Entry { id: Blake3_256.id(b"new"), len: 100 }];
        ins.extend_from_slice(&base);
        let added = new_objects(&s, old, build(&s, &ins)) - 1; // the new chunk is not a node
        eprintln!("insert: {added} new nodes of {nodes}");
        assert!(added <= 6, "insert: {added} new nodes of {nodes}");

        let added = new_objects(&s, old, build(&s, &base[1..]));
        eprintln!("delete: {added} new nodes of {nodes}");
        assert!(added <= 6, "delete: {added} new nodes of {nodes}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn nodes_stay_within_the_size_limits() {
        let s = fake_store();
        let root = build(&s, &fake(100_000));
        let mut todo = vec![root];
        let mut sizes = Vec::new();
        while let Some(id) = todo.pop() {
            let n = load_node(&s, &id).unwrap();
            sizes.push(n.entries.len());
            if n.level > 0 {
                todo.extend(n.entries.iter().map(|e| e.id));
            }
        }
        // Every node but the last of its level has NODE_MIN..=LEAF_ENTRIES.
        let small = sizes.iter().filter(|&&n| n < NODE_MIN).count();
        assert!(small <= 3, "{small} small nodes: {sizes:?}");
        assert!(sizes.iter().all(|&n| n <= LEAF_ENTRIES));
        let leaves = sizes.len() - 1;
        let mean = 100_000 / leaves.max(1);
        assert!((300..=1200).contains(&mean), "mean {mean} entries per leaf");
    }

    // ── splice ──

    /// The new content of a splice, from a slice.
    struct VecSource<'a>(&'a [u8]);

    impl SpliceSource for VecSource<'_> {
        fn read(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
            Ok(self.0[offset as usize..offset as usize + len].to_vec())
        }
    }

    /// xorshift64: test data and edits without a dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }

        fn bytes(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.next() as u8).collect()
        }
    }

    /// No compression: the IDs hash the raw bytes, so keys stay the same.
    fn fast_store() -> ChunkStore {
        ChunkStore::on_mem(Arc::new(MemShared::new()), Options { zstd_level: 0, ..Options::default() }).unwrap()
    }

    fn full_write(s: &ChunkStore, data: &[u8]) -> ObjectId {
        let mut w = FileWriter::new();
        for piece in data.chunks(1 << 20) {
            w.write(s, piece).unwrap();
        }
        w.finish(s).unwrap()
    }

    /// An edit of a base: keep the first `keep` base bytes, zeros up to
    /// `new_len`, then new bytes in the `changed` ranges.
    struct Edit {
        keep: u64,
        changed: Vec<Range<u64>>,
        new_len: u64,
    }

    fn new_content(base: &[u8], ed: &Edit, rng: &mut Rng) -> Vec<u8> {
        let mut d = base[..ed.keep as usize].to_vec();
        d.resize(ed.new_len as usize, 0);
        for c in &ed.changed {
            let fresh = rng.bytes((c.end - c.start) as usize);
            d[c.start as usize..c.end as usize].copy_from_slice(&fresh);
        }
        d
    }

    /// Splice `ed` into `base` and check the key against a full write of
    /// the new bytes, and the bytes read back.
    fn check_splice(s: &ChunkStore, base: Option<(ObjectId, &[u8])>, ed: &Edit, rng: &mut Rng, what: &str) -> SpliceStats {
        let old: &[u8] = base.map_or(&[], |b| b.1);
        let data = new_content(old, ed, rng);
        let (key, st) = splice(s, base.map(|b| b.0), ed.keep, &ed.changed, ed.new_len, &mut VecSource(&data)).unwrap();
        assert_eq!(key, full_write(s, &data), "{what}: keep {} changed {:?} new_len {}", ed.keep, ed.changed, ed.new_len);
        let got = FileReader::open(s, key).unwrap().read(s, 0, data.len()).unwrap();
        assert!(got == data, "{what}: read back");
        st
    }

    /// Sorted ranges without overlaps inside [0, len).
    fn extents(rng: &mut Rng, len: u64, count: usize, max_len: u64) -> Vec<Range<u64>> {
        let mut starts: Vec<u64> = (0..count).map(|_| rng.below(len)).collect();
        starts.sort_unstable();
        starts.dedup();
        let mut out: Vec<Range<u64>> = Vec::new();
        for (i, &a) in starts.iter().enumerate() {
            let next = starts.get(i + 1).copied().unwrap_or(len);
            let b = (a + 1 + rng.below(max_len)).min(next);
            out.push(a..b);
        }
        out
    }

    /// Old chunk cuts of `data` (the ends of its chunks).
    fn cuts(data: &[u8]) -> Vec<u64> {
        chunk_ranges(data).iter().map(|r| r.end as u64).collect()
    }

    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_splice_gives_the_same_key_as_a_full_write() {
        let s = fast_store();
        let mut rng = Rng(0x5eed_1234_abcd_0001);
        let base = rng.bytes(1 << 20);
        let n = base.len() as u64;
        let key = full_write(&s, &base);
        let b = Some((key, &base[..]));
        let old = cuts(&base);
        for i in 0..320 {
            let kind = i % 10;
            let ed = match kind {
                // Overwrite that starts on an old cut.
                0 => {
                    let c = old[rng.below(old.len() as u64 - 1) as usize];
                    Edit { keep: n, changed: vec![c..(c + 1 + rng.below(20_000)).min(n)], new_len: n }
                }
                // Overwrite that starts anywhere (it may reach the end).
                1 => {
                    let a = rng.below(n);
                    Edit { keep: n, changed: vec![a..(a + 1 + rng.below(20_000)).min(n)], new_len: n }
                }
                // Append.
                2 => {
                    let k = 1 + rng.below(100_000);
                    Edit { keep: n, changed: vec![n..n + k], new_len: n + k }
                }
                // Pure shrink (every other time to an old cut).
                3 => {
                    let m = if i % 20 == 3 { old[rng.below(old.len() as u64 - 1) as usize] } else { rng.below(n) };
                    Edit { keep: m, changed: vec![], new_len: m }
                }
                // Shrink, then extend with zeros (and maybe a write).
                4 => {
                    let keep = rng.below(n);
                    let new_len = keep + 1 + rng.below(2 * n);
                    let changed = if i % 20 == 4 { extents(&mut rng, new_len, 1, 5000) } else { vec![] };
                    Edit { keep, changed, new_len }
                }
                // Extend with zeros.
                5 => Edit { keep: n, changed: vec![], new_len: n + 1 + rng.below(200_000) },
                // 2-5 extents at once, with a size change.
                6 => {
                    let new_len = n - 50_000 + rng.below(100_000);
                    let keep = rng.below(n.min(new_len) + 1).max(n.min(new_len) - 1000);
                    let changed = extents(&mut rng, new_len, 2 + (i / 10) % 4, 20_000);
                    Edit { keep, changed, new_len }
                }
                // No base.
                7 => {
                    let new_len = rng.below(300_000);
                    let changed = if new_len == 0 { vec![] } else { extents(&mut rng, new_len, 3, 100_000) };
                    let ed = Edit { keep: 0, changed, new_len };
                    check_splice(&s, None, &ed, &mut rng, "no base");
                    continue;
                }
                // New length 0.
                8 => Edit { keep: 0, changed: vec![], new_len: 0 },
                // Two extents, the second on the old cut after the first:
                // the re-chunk must take in a region that starts at its
                // resync point.
                _ => {
                    let j = rng.below(old.len() as u64 - 3) as usize;
                    let (c0, c1) = (old[j], old[j + 1]);
                    Edit { keep: n, changed: vec![c0 + 100..c0 + 101, c1..c1 + 3], new_len: n }
                }
            };
            check_splice(&s, b, &ed, &mut rng, &format!("edit {i} kind {kind}"));
        }
    }

    /// Start offsets of the leaves of a tree.
    fn leaf_starts(s: &ChunkStore, key: ObjectId) -> Vec<u64> {
        let mut c = Cursor::new(s, load_node(s, &key).unwrap()).unwrap();
        let mut out = Vec::new();
        while !c.at_end() {
            if c.path.last().unwrap().1 == 0 {
                out.push(c.off);
            }
            c.next(s).unwrap();
        }
        out
    }

    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_splice_across_many_leaves_gives_the_same_key() {
        let s = fast_store();
        let mut rng = Rng(0x5eed_1234_abcd_0002);
        let base = rng.bytes(32 << 20);
        let n = base.len() as u64;
        let key = full_write(&s, &base);
        let leaves = leaf_starts(&s, key);
        assert!(leaves.len() >= 3, "{} leaves", leaves.len());
        let lb = leaves[leaves.len() / 2];
        // The start of the last chunk of the leaf before `lb`. A change in
        // its first CHUNK_MIN bytes (not hashed by FastCDC) keeps the cut at
        // `lb` but changes the chunk ID: the re-chunk resyncs at `lb` while
        // the writer still holds entries of the new leaf.
        let old = cuts(&base);
        let c = old[old.partition_point(|&x| x < lb) - 1];
        let b = Some((key, &base[..]));
        let edits = [
            ("near the start", Edit { keep: n, changed: vec![100..4196], new_len: n }),
            ("in the middle", Edit { keep: n, changed: vec![n / 2..n / 2 + 4096], new_len: n }),
            ("at a leaf boundary", Edit { keep: n, changed: vec![lb..lb + 4096], new_len: n }),
            ("before a leaf boundary", Edit { keep: n, changed: vec![lb - 10..lb], new_len: n }),
            ("in the last chunk of a leaf", Edit { keep: n, changed: vec![c + 10..c + 11], new_len: n }),
            ("near the end", Edit { keep: n, changed: vec![n - 5000..n - 1000], new_len: n }),
            ("append", Edit { keep: n, changed: vec![n..n + 50_000], new_len: n + 50_000 }),
            ("shrink", Edit { keep: n - 100_000, changed: vec![], new_len: n - 100_000 }),
            ("shrink to a leaf boundary", Edit { keep: lb, changed: vec![], new_len: lb }),
            ("extend", Edit { keep: n, changed: vec![], new_len: n + 100_000 }),
            ("shrink then extend", Edit { keep: n / 2, changed: vec![n / 2 + 10..n / 2 + 20], new_len: n + 1000 }),
        ];
        for (what, ed) in &edits {
            check_splice(&s, b, ed, &mut rng, what);
        }
    }

    /// The five profiles of Phase 22 (4/8/32 to 32/128/512 KiB).
    fn five_profiles() -> Vec<ChunkProfile> {
        [(4, 8, 32), (8, 16, 64), (8, 32, 128), (16, 64, 256), (32, 128, 512)]
            .into_iter()
            .map(|(a, b, c)| ChunkProfile::new(a << 10, b << 10, c << 10).unwrap())
            .collect()
    }

    /// The premise of the zero shortcut: FastCDC cuts zeros at the max
    /// chunk size of the profile.
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri")]
    fn zero_runs_cut_at_max_for_each_profile() {
        for p in five_profiles() {
            let max = p.max() as usize;
            let lens: Vec<usize> = p.ranges(&vec![0u8; 4 * max + 100]).iter().map(|r| r.len()).collect();
            assert_eq!(lens, vec![max, max, max, max, 100], "{p}");
        }
    }

    /// The zero shortcut and the re-chunk of `splice` follow the store
    /// profile: the key is the key of a full write in that store.
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri")]
    fn a_splice_over_zeros_gives_the_key_of_a_full_write_for_each_profile() {
        for p in five_profiles() {
            let s = ChunkStore::on_mem(Arc::new(MemShared::new()), Options { zstd_level: 0, profile: p, ..Options::default() }).unwrap();
            let max = p.max() as u64;
            let mut rng = Rng(0x5eed_2201_abcd_0001);
            let mut base = vec![0u8; 4 * max as usize];
            base.extend(rng.bytes(3 * max as usize));
            let n = base.len() as u64;
            let b = Some((full_write(&s, &base), &base[..]));
            let at = max / 2 + 7;
            let overwrite = Edit { keep: n, changed: vec![at..at + 1024], new_len: n };
            check_splice(&s, b, &overwrite, &mut rng, &format!("{p}: overwrite"));
            let extend = Edit { keep: n, changed: vec![], new_len: n + 4 * max };
            let st = check_splice(&s, b, &extend, &mut rng, &format!("{p}: extend"));
            assert!(st.zero_runs > 0, "{p}: {st:?}");
            let shrink = Edit { keep: 2 * max + 123, changed: vec![10..110], new_len: 2 * max + 123 };
            check_splice(&s, b, &shrink, &mut rng, &format!("{p}: shrink"));
        }
    }

    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_splice_over_zeros_and_repeating_data_gives_the_same_key() {
        let s = fast_store();
        let mut rng = Rng(0x5eed_1234_abcd_0003);
        let n = 8u64 << 20;
        let zeros = vec![0u8; n as usize];
        let pattern = rng.bytes(4096);
        let periodic: Vec<u8> = pattern.iter().copied().cycle().take(n as usize).collect();
        for (what, base) in [("zeros", &zeros), ("periodic", &periodic)] {
            let key = full_write(&s, base);
            let b = Some((key, &base[..]));
            let mut zero_runs = 0;
            for i in 0..20 {
                let ed = match i % 4 {
                    // Small overwrites in the middle of the run.
                    0 | 1 => Edit { keep: n, changed: extents(&mut rng, n, 1 + i % 3, 8192), new_len: n },
                    // A write past the end.
                    2 => {
                        let a = n + rng.below(1 << 20);
                        Edit { keep: n, changed: vec![a..a + 4096], new_len: a + 4096 }
                    }
                    // A shrink and a write.
                    _ => {
                        let keep = n / 2 + rng.below(n / 4);
                        Edit { keep, changed: extents(&mut rng, keep, 1, 4096), new_len: keep }
                    }
                };
                let st = check_splice(&s, b, &ed, &mut rng, &format!("{what} edit {i}"));
                zero_runs += st.zero_runs;
                if what == "zeros" && i % 4 < 2 {
                    // The zero shortcut ends the re-chunk of a small write
                    // soon, also off the old 32 KiB grid.
                    assert!(st.rechunked <= 256 << 10, "{what} edit {i}: {st:?}");
                }
            }
            if what == "zeros" {
                assert!(zero_runs > 0, "{what}: no zero runs");
            }
        }
        // Extend the zero base by 64 MiB of zeros.
        let key = full_write(&s, &zeros);
        let ed = Edit { keep: n, changed: vec![], new_len: n + (64 << 20) };
        let st = check_splice(&s, Some((key, &zeros[..])), &ed, &mut rng, "extend by 64 MiB");
        assert!(st.zero_runs >= 2000 && st.rechunked <= 256 << 10, "extend: {st:?}");
    }

    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_small_splice_reuses_old_nodes() {
        // It also names fake chunks (a deep tree), so no links are recorded.
        let s = fake_store();
        let mut rng = Rng(0x5eed_1234_abcd_0004);
        let base = rng.bytes(32 << 20);
        let n = base.len() as u64;
        let key = full_write(&s, &base);
        let ed = Edit { keep: n, changed: vec![n / 2..n / 2 + 4096], new_len: n };
        let data = new_content(&base, &ed, &mut rng);
        let (got, st) = splice(&s, Some(key), ed.keep, &ed.changed, ed.new_len, &mut VecSource(&data)).unwrap();
        let added = new_objects(&s, key, got);
        eprintln!(
            "small splice: rechunked {} B, reused entries {}, reused nodes {}, new objects {added}",
            st.rechunked, st.reused_entries, st.reused_nodes
        );
        assert_eq!(got, full_write(&s, &data));
        assert!(st.rechunked <= 256 << 10, "{st:?}");
        assert!(st.reused_nodes >= 1, "{st:?}");
        assert!(added <= 12, "{added} new objects");

        // A deep tree (fake chunks, 8 GB): whole level-1 nodes are reused
        // and the key is still the writer's key.
        let fk = fake(1_000_000);
        let root = build(&s, &fk);
        assert!(load_node(&s, &root).unwrap().level >= 2);
        let len = fk.len() as u64 * 8192;
        let (same, st) = splice(&s, Some(root), len, &[], len, &mut VecSource(&[])).unwrap();
        assert_eq!(same, root, "no change: {st:?}");
        // Leaf-only reuse would take about one node per leaf.
        let leaves = leaf_starts(&s, root).len() as u64;
        assert!(st.reused_nodes + 60 < leaves, "no change: {st:?}, {leaves} leaves");
        // Shrink to an old cut: the chunk before it is cut again.
        let j = 900_000;
        let last = rng.bytes(8192);
        let mut src = TailSource { at: (j as u64 - 1) * 8192, data: &last };
        let (got, st) = splice(&s, Some(root), j as u64 * 8192, &[], j as u64 * 8192, &mut src).unwrap();
        let mut w = FileWriter::new();
        for e in &fk[..j - 1] {
            w.push_entry(&s, 0, *e).unwrap();
        }
        w.write(&s, &last).unwrap();
        assert_eq!(got, w.finish(&s).unwrap(), "shrink: {st:?}");
        assert!(st.reused_entries < 5000, "shrink: {st:?}");

        // #108: the walk to a cut in the middle loads only the nodes on the
        // path to it, not the first leaf under each whole node it reuses.
        let j = 500_000;
        let last = rng.bytes(8192);
        let mut src = TailSource { at: (j as u64 - 1) * 8192, data: &last };
        let (got, st) = splice(&s, Some(root), j as u64 * 8192, &[], j as u64 * 8192, &mut src).unwrap();
        let mut w = FileWriter::new();
        for e in &fk[..j - 1] {
            w.push_entry(&s, 0, *e).unwrap();
        }
        w.write(&s, &last).unwrap();
        assert_eq!(got, w.finish(&s).unwrap(), "middle cut: {st:?}");
        eprintln!("middle cut of {leaves} leaves: {st:?}");
        assert!(st.nodes_loaded <= 16, "middle cut loaded {} nodes: {st:?}", st.nodes_loaded);
    }

    /// A `VecSource` that counts the reads and bytes the splice asks for.
    struct CountingSource<'a> {
        data: &'a [u8],
        asked: u64,
        calls: u64,
    }

    impl SpliceSource for CountingSource<'_> {
        fn read(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
            self.asked += len as u64;
            self.calls += 1;
            Ok(self.data[offset as usize..offset as usize + len].to_vec())
        }
    }

    /// Many small scattered writes (a rebase of random 4 KiB writes): the
    /// splice reads about the bytes it cuts again, not a full read-ahead of
    /// 2 * CHUNK_MAX past each change (that read three times the re-chunked
    /// bytes, and a mount reads and verifies each of them from the store).
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn scattered_small_edits_read_little_more_than_they_rechunk() {
        let s = fast_store();
        let mut rng = Rng(0x5eed_1234_abcd_0005);
        let base = rng.bytes(16 << 20);
        let n = base.len() as u64;
        let key = full_write(&s, &base);
        // 1000 writes of 4 KiB at 4 KiB-aligned offsets, and two of 256 KiB.
        let mut starts: Vec<u64> = (0..1000).map(|_| rng.below(n / 4096) * 4096).collect();
        starts.push(n / 3 / 4096 * 4096);
        starts.push(2 * n / 3 / 4096 * 4096);
        starts.sort_unstable();
        starts.dedup();
        let mut changed: Vec<Range<u64>> = Vec::new();
        for (i, &a) in starts.iter().enumerate() {
            let len = if a == n / 3 / 4096 * 4096 || a == 2 * n / 3 / 4096 * 4096 { 256 << 10 } else { 4096 };
            let b = (a + len).min(starts.get(i + 1).copied().unwrap_or(n));
            changed.push(a..b);
        }
        let ed = Edit { keep: n, changed, new_len: n };
        let data = new_content(&base, &ed, &mut rng);
        let mut src = CountingSource { data: &data, asked: 0, calls: 0 };
        let (got, st) = splice(&s, Some(key), ed.keep, &ed.changed, ed.new_len, &mut src).unwrap();
        assert_eq!(got, full_write(&s, &data), "the key of a full write");
        let ratio = src.asked as f64 / st.rechunked as f64;
        eprintln!("scattered edits: rechunked {} B, asked {} B ({ratio:.2}x)", st.rechunked, src.asked);
        assert!(src.asked <= st.rechunked + st.rechunked / 3, "asked {} B to re-chunk {} B ({ratio:.2}x)", src.asked, st.rechunked);
    }

    /// A re-chunk that does not resync (a small write into repeating data
    /// shifts every later cut) runs to the end of the content. The small
    /// read steps past a change grow, so such a run reads big pieces (each
    /// read is re-chunked again with the bytes kept from the last one).
    #[test]
    #[cfg_attr(miri, ignore = "too slow under Miri (over 300 s in the probe)")]
    fn a_long_rechunk_run_reads_big_pieces() {
        let s = fast_store();
        let mut rng = Rng(0x5eed_1234_abcd_0006);
        let n = 8usize << 20;
        let pattern = rng.bytes(4096);
        let base: Vec<u8> = pattern.iter().copied().cycle().take(n).collect();
        let key = full_write(&s, &base);
        // Whether a write shifts the cuts for good depends on where it ends:
        // take the first of these writes whose re-chunk runs to the end.
        let mut long_runs = 0;
        for len in [4096u64, 5000, 8192, 10_000, 100_000, 262_144] {
            let a = (1u64 << 20) + 100;
            let ed = Edit { keep: n as u64, changed: vec![a..a + len], new_len: n as u64 };
            let data = new_content(&base, &ed, &mut rng);
            let mut src = CountingSource { data: &data, asked: 0, calls: 0 };
            let (got, st) = splice(&s, Some(key), ed.keep, &ed.changed, ed.new_len, &mut src).unwrap();
            assert_eq!(got, full_write(&s, &data), "write of {len}: the key of a full write");
            eprintln!("write of {len}: rechunked {} B, asked {} B in {} reads", st.rechunked, src.asked, src.calls);
            if st.rechunked > 4 << 20 {
                long_runs += 1;
                // About CHUNK_MAX per read (the buffer holds 2 * CHUNK_MAX);
                // CHUNK_AVG steps would give a quarter of that.
                assert!(src.asked >= src.calls * CHUNK_MAX as u64 / 2, "write of {len}: {} B in {} reads", src.asked, src.calls);
            }
        }
        assert!(long_runs > 0, "no write made a long re-chunk run");
    }

    /// New bytes that start at `at` (the splice reads nothing before).
    struct TailSource<'a> {
        at: u64,
        data: &'a [u8],
    }

    impl SpliceSource for TailSource<'_> {
        fn read(&mut self, offset: u64, len: usize) -> Result<Vec<u8>> {
            let i = (offset - self.at) as usize;
            Ok(self.data[i..i + len].to_vec())
        }
    }

    // A crafted child at level 255 gives an error on read, never an
    // overflow panic.
    #[test]
    fn a_read_of_a_level_255_child_is_an_error_not_a_panic() {
        let s = fast_store();
        let chunk = s.put(&[7u8; 50]).unwrap();
        let top_level = s.put(&encode_node(255, &[Entry { id: chunk, len: 50 }])).unwrap();
        let root = s.put(&encode_node(1, &[Entry { id: top_level, len: 50 }])).unwrap();
        let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            FileReader::open(&s, root).and_then(|mut r| r.read(&s, 0, 10))
        }));
        assert!(matches!(got, Ok(Err(Error::Corrupt(_)))), "{got:?}");
    }

    // A crafted base tree gives an error, never a panic.
    #[test]
    fn a_splice_of_a_malformed_tree_is_an_error_not_a_panic() {
        let s = fast_store();
        let chunk = s.put(&[7u8; 50]).unwrap();
        let e = |id, len| Entry { id, len };
        let leaf = s.put(&encode_node(0, &[e(chunk, 50)])).unwrap();
        let empty = s.put(&encode_node(0, &[])).unwrap();
        let wrong_level = s.put(&encode_node(2, &[e(chunk, 50)])).unwrap();
        let top_level = s.put(&encode_node(255, &[e(chunk, 50)])).unwrap();
        for (what, child, claim) in [
            ("longer claim", leaf, 100),
            ("empty child", empty, 10),
            ("wrong level", wrong_level, 50),
            ("level 255", top_level, 50),
        ] {
            let root = s.put(&encode_node(1, &[e(child, claim)])).unwrap();
            let data = vec![0u8; claim as usize];
            let got = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                splice(&s, Some(root), claim, &[0..1], claim, &mut VecSource(&data))
            }));
            assert!(matches!(got, Ok(Err(Error::Corrupt(_)))), "{what}: {got:?}");
        }
        // A broken precondition is an error too.
        let root = s.put(&encode_node(1, &[e(leaf, 50)])).unwrap();
        let data = vec![0u8; 60];
        let bad = |keep, changed: &[Range<u64>], new_len| {
            matches!(splice(&s, Some(root), keep, changed, new_len, &mut VecSource(&data)), Err(Error::Io(_)))
        };
        assert!(bad(51, &[], 60), "keep past the base");
        assert!(bad(50, &[5..10, 0..2], 60), "unsorted ranges");
        assert!(bad(50, &[5..61], 60), "range past the new length");
    }
    // ── The write buffer (plan 41-27) ────────────────────────────────────────

    /// Bytes of a repeatable stream that does not compress.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect()
    }

    fn mem_store(profile: ChunkProfile) -> ChunkStore {
        ChunkStore::on_mem(Arc::new(MemShared::new()), Options { profile, ..Options::default() }).unwrap()
    }

    /// The key of `data` from its chunks as FastCDC cuts the whole data: no
    /// write buffer is in this path.
    fn oracle_key(s: &ChunkStore, data: &[u8]) -> ObjectId {
        let mut w = FileWriter::default();
        for r in s.profile().ranges(data) {
            let id = s.put(&data[r.clone()]).unwrap();
            w.push(s, 0, Entry { id, len: r.len() as u64 }).unwrap();
        }
        w.finish(s).unwrap()
    }

    /// Write `data` in pieces of the sizes that `next` gives. With `steps`,
    /// each piece is written as the mount does it: into a clone, which then
    /// replaces the writer. The held bytes must stay below `max` + 1 MiB.
    fn key_in_pieces(s: &ChunkStore, data: &[u8], mut next: impl FnMut() -> usize, steps: bool) -> ObjectId {
        let bound = s.profile().max() as usize + BLOCK;
        let mut w = FileWriter::default();
        let mut at = 0;
        while at < data.len() {
            let end = (at + next().max(1)).min(data.len());
            if steps {
                let mut c = w.clone();
                c.write(s, &data[at..end]).unwrap();
                w = c;
            } else {
                w.write(s, &data[at..end]).unwrap();
            }
            assert!(w.held < s.profile().max() as usize, "{} bytes held at {end}", w.held);
            assert!(w.held + w.head <= bound + BLOCK, "{} bytes held at {end}", w.held);
            at = end;
        }
        assert_eq!(w.len(), data.len() as u64);
        w.finish(s).unwrap()
    }

    #[test]
    fn the_key_is_the_key_of_the_whole_data_for_any_write_sizes_and_steps() {
        let mib = |n: u32| n << 20;
        // The zero run is longer than the max, so a chunk is cut at the max.
        let profiles = [
            (ChunkProfile::DEFAULT, 1 << 20, 100_000, true),
            (ChunkProfile::new(64 << 10, 256 << 10, 1 << 20).unwrap(), 3 << 20, 1_300_000, true),
            (ChunkProfile::new(mib(1), mib(4), mib(16)).unwrap(), 20 << 20, 17 << 20, false),
        ];
        for (profile, size, zeros, every_piece) in profiles {
            let s = mem_store(profile);
            // Noise, then a run of zeros, then noise again.
            let (a, z) = ((size - zeros) / 2, zeros);
            let mut data = noise(a, 1);
            data.extend(std::iter::repeat_n(0u8, z));
            data.extend(noise(size - a - z, 2));
            let want = oracle_key(&s, &data);
            let mut rnd = 7u64;
            let mut sizes = move || {
                rnd = rnd.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                match (rnd >> 33) % 6 {
                    0 => 1 + (rnd >> 40) as usize % 100,
                    1 => 4096,
                    2 => 100_000 + (rnd >> 40) as usize % 50_000,
                    3 => BLOCK,
                    4 => BLOCK + 1 + (rnd >> 40) as usize % 1000,
                    _ => 3 * BLOCK + (rnd >> 40) as usize % 7,
                }
            };
            for steps in [false, true] {
                assert_eq!(key_in_pieces(&s, &data, &mut sizes, steps), want, "{profile} steps={steps} random pieces");
            }
            let pieces: &[usize] = if every_piece { &[7, 4096, BLOCK, 5 * BLOCK + 3] } else { &[5 * BLOCK + 3] };
            for &piece in pieces {
                assert_eq!(key_in_pieces(&s, &data, || piece, true), want, "{profile} pieces of {piece}");
            }
            let mut one = FileWriter::default();
            one.write(&s, &data).unwrap();
            assert_eq!(one.finish(&s).unwrap(), want, "{profile} one write");
        }
    }

    #[test]
    fn a_clone_shares_the_full_blocks_and_a_writer_holds_at_most_max_and_a_block() {
        let s = mem_store(ChunkProfile::new(1 << 20, 4 << 20, 16 << 20).unwrap());
        let mut w = FileWriter::default();
        // 5 MiB is below the max of 16 MiB: nothing is cut, five blocks are held.
        w.write(&s, &noise(5 << 20, 3)).unwrap();
        assert_eq!(w.held, 5 << 20);
        let mut c = w.clone();
        for (a, b) in w.blocks.iter().zip(c.blocks.iter()) {
            assert!(Arc::ptr_eq(a, b), "a clone copied a block");
        }
        // A write into the clone changes no byte that the writer holds.
        c.write(&s, &noise(100, 4)).unwrap();
        assert_eq!(w.held, 5 << 20);
        assert_eq!(c.held, (5 << 20) + 100);
        // The writer never holds 16 MiB after a write: it cuts at the max.
        w.write(&s, &noise(14 << 20, 5)).unwrap();
        assert!(w.held < 16 << 20 && w.held + w.head <= (16 << 20) + BLOCK, "held {}", w.held);
    }

    /// `for_each_entry` gives the level-0 entries in byte order, with their
    /// lengths, through three levels of nodes (a tree made by hand: 3 nodes
    /// of level 1 with 3 leaves of 5 entries each), and a node of the wrong
    /// level is `Corrupt`.
    #[test]
    fn for_each_entry_gives_the_chunks_in_order_through_levels() {
        let s = fake_store();
        let mut base = fake(45);
        for (i, e) in base.iter_mut().enumerate() {
            e.len = 1 + i as u64 % 7;
        }
        let node = |level: u8, entries: &[Entry]| {
            let id = s.put(&encode_node(level, entries)).unwrap();
            Entry { id, len: entries.iter().map(|e| e.len).sum() }
        };
        let leaves: Vec<Entry> = base.chunks(5).map(|c| node(0, c)).collect();
        let mids: Vec<Entry> = leaves.chunks(3).map(|c| node(1, c)).collect();
        let root = node(2, &mids).id;
        let mut got = Vec::new();
        for_each_entry(&s, root, |id, len| got.push((id, len))).unwrap();
        let want: Vec<(ObjectId, u64)> = base.iter().map(|e| (e.id, e.len)).collect();
        assert_eq!(got, want);
        // A level-2 node that names a leaf skips a level.
        let bad = node(2, &leaves[..2]).id;
        assert!(matches!(for_each_entry(&s, bad, |_, _| {}), Err(Error::Corrupt(_))));
    }

    /// `push_chunk` names a chunk that is in the store: the bytes read back
    /// are the bytes written before it, the chunk, and the bytes after it.
    /// The bytes before it are cut as their own chunks (none spans the
    /// pushed chunk), and the pushed chunk is one entry, not cut again.
    #[test]
    fn push_chunk_appends_an_existing_chunk_as_one_entry() {
        let s = mem_store(ChunkProfile::new(4096, 8192, 32768).unwrap());
        let file = noise(200_000, 11);
        let mut fw = FileWriter::default();
        fw.write(&s, &file).unwrap();
        let file_key = fw.finish(&s).unwrap();
        let mut chunks = Vec::new();
        for_each_entry(&s, file_key, |id, len| chunks.push((id, len))).unwrap();
        assert!(chunks.len() > 3, "{} chunks", chunks.len());

        let head = noise(1500, 12);
        let tail = noise(700, 13);
        let mut w = FileWriter::default();
        w.write(&s, &head).unwrap();
        for (id, len) in &chunks {
            w.push_chunk(&s, *id, *len).unwrap();
        }
        w.write(&s, &tail).unwrap();
        assert_eq!(w.len(), (head.len() + file.len() + tail.len()) as u64);
        let view = w.finish(&s).unwrap();

        let want = [head.as_slice(), &file, &tail].concat();
        let mut r = FileReader::open(&s, view).unwrap();
        assert_eq!(r.len(), want.len() as u64);
        assert!(r.read(&s, 0, want.len()).unwrap() == want, "the view reads back");
        let mut entries = Vec::new();
        for_each_entry(&s, view, |id, len| entries.push((id, len))).unwrap();
        assert_eq!(entries.first().map(|e| e.1), Some(head.len() as u64), "the head is its own chunk");
        assert_eq!(&entries[1..=chunks.len()], &chunks[..], "the file chunks are entries as they are");
        assert_eq!(entries.len(), chunks.len() + 2, "the tail is its own chunk");
    }

    /// A hasher that marks the first digest of an object above 1 MiB on a
    /// thread named `cut`, and then gives the digest of BLAKE3. A cut that
    /// hashes such an object holds `WINDOW` (it hashes the window that it
    /// cut there), and its put waits for a large slot after the hash.
    struct CutMark {
        seen: std::sync::atomic::AtomicBool,
    }

    impl ObjectHasher for CutMark {
        fn name(&self) -> &'static str {
            Blake3_256.name()
        }
        fn tag(&self) -> u8 {
            Blake3_256.tag()
        }
        fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
            if data.len() > SHARED_WINDOW_ABOVE && std::thread::current().name() == Some("cut") {
                self.seen.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            Blake3_256.digest(data)
        }
        fn stream(&self) -> Box<dyn object_core::hash::StreamDigest> {
            Blake3_256.stream()
        }
    }

    /// A store clock that passes each call to a `ManualClock`, and marks a
    /// wait in slices of the thread named `cut` (a slot wait on the clock).
    struct CutClock {
        clock: Arc<storage_engine::ManualClock>,
        sliced: std::sync::atomic::AtomicBool,
    }

    impl storage_engine::Clock for CutClock {
        fn now(&self) -> std::time::Duration {
            self.clock.now()
        }
        fn sleep(&self, d: std::time::Duration) {
            self.clock.sleep(d);
        }
        fn slice(&self, left: std::time::Duration, s: storage_engine::InScope) -> std::time::Duration {
            let got = self.clock.slice(left, s);
            if std::thread::current().name() == Some("cut") {
                self.sliced.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            got
        }
        fn wait_ends(&self, s: storage_engine::InScope) {
            self.clock.wait_ends(s);
        }
        fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
            self.clock.track(name)
        }
    }

    /// Ends the hold of the pack writes when it drops, also when the test
    /// fails: a held cut would keep `WINDOW` for the other tests.
    struct Unhold(Arc<MemShared>);

    impl Drop for Unhold {
        fn drop(&mut self) {
            self.0.hold_writes(false);
            self.0.hold_with_no_cap(false);
        }
    }

    /// ENG-02 / SC3 (#734): a big-chunk cut whose put waits for a large slot
    /// does not hold `WINDOW`, so another writer can take it. Two held large
    /// uploads fill the two large slots; a `FileWriter` on another thread
    /// writes 4 MiB and finishes, so its cut (a window of 4 MiB, through
    /// `WINDOW`) puts a large chunk and waits. On the base the cut holds
    /// `WINDOW` across the put.
    #[test]
    fn window_is_free_while_a_big_chunk_cut_waits_for_a_large_slot() {
        use std::time::{Duration, Instant};
        const MIB: usize = 1 << 20;
        // The real-time bound of an event of another thread.
        const EVENT: Duration = Duration::from_secs(20);
        let noise = |n: u64, len: usize| -> Vec<u8> {
            let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 24) as u8
                })
                .collect()
        };
        let mark: &'static CutMark = Box::leak(Box::new(CutMark { seen: false.into() }));
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let mut st = storage_engine::Store::new(m.clone(), m.clone(), dir.path().join("scratch"));
        st.t.large_seals_in_flight = Some(2);
        let clock = Arc::new(CutClock { clock: storage_engine::ManualClock::new(), sliced: false.into() });
        st.clock = clock.clone();
        let profile = ChunkProfile::new(MIB as u32, 2 * MIB as u32, 4 * MIB as u32).unwrap();
        let s = Arc::new(ChunkStore::new(st, Options { profile, hasher: mark, ..Options::default() }).unwrap());
        // The end of each hold is an event of this test only.
        m.hold_with_no_cap(true);
        m.hold_writes(true);
        let _unhold = Unhold(m.clone());
        // Two large objects: their uploads (on the upload threads of the
        // writer) wait in the backend and hold the two large slots.
        for n in 0..2 {
            s.put(&noise(n, 3 * MIB / 2)).unwrap();
        }
        let end = Instant::now() + EVENT;
        while m.held_writes() < 2 {
            assert!(Instant::now() < end, "held writes: {}", m.held_writes());
            // real time: event poll: the held large uploads
            std::thread::sleep(Duration::from_millis(2));
        }
        let data = noise(7, 4 * MIB);
        let (front, bytes) = (s.clone(), data.clone());
        let cut = std::thread::Builder::new()
            .name("cut".to_string())
            .spawn(move || {
                let mut w = FileWriter::new();
                for part in bytes.chunks(MIB) {
                    w.write(&front, part)?;
                }
                w.finish(&front)
            })
            .unwrap();
        // The cut waits for a large slot: it has hashed its big chunk (on the
        // base, its put then waits for a slot with no clock), or it waits on
        // the clock (a slot wait in slices).
        let waits = || mark.seen.load(std::sync::atomic::Ordering::SeqCst) || clock.sliced.load(std::sync::atomic::Ordering::SeqCst);
        let end = Instant::now() + EVENT;
        while !waits() {
            assert!(Instant::now() < end, "the cut did not hash a big chunk and did not wait on the clock");
            // real time: event poll: the hash of the big chunk of the cut, or its slot wait
            std::thread::sleep(Duration::from_millis(2));
        }
        let end = Instant::now() + EVENT;
        while WINDOW.try_lock().is_err() {
            assert!(Instant::now() < end, "WINDOW is held while the cut waits for a slot");
            // real time: event poll: WINDOW free while the cut waits
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(!cut.is_finished(), "the cut did not wait for a large slot");
        assert_eq!(m.held_writes(), 2, "the held uploads did not end");
        m.hold_writes(false);
        let key = cut.join().unwrap().unwrap();
        s.sync().unwrap();
        let mut r = FileReader::open(&s, key).unwrap();
        assert!(r.read(&s, 0, data.len()).unwrap() == data, "the file reads back");
    }

    // ── ENG-02: the rules of the WINDOW loop (Plan 70-06) ─────────────────────

    use storage_engine::Clock as _;

    /// 1 MiB.
    const MIB: usize = 1 << 20;
    /// The data of one big-chunk cut: 1 MiB and 64 KiB. Its first chunk is
    /// at least 1 MiB (the least chunk of the profile), so it is cut through
    /// `WINDOW` and is a large object; the rest is less than 1 MiB and is no
    /// large object.
    const BIG_FILE: usize = MIB + (64 << 10);
    /// One step of the clock.
    const STEP: std::time::Duration = std::time::Duration::from_secs(1);
    /// The real-time bound of an event of another thread.
    const EVENT: std::time::Duration = std::time::Duration::from_secs(20);

    /// Waits (real time, at most `EVENT`) until `cond` is true; else the
    /// test fails with `what()`.
    fn wait_for(what: &dyn Fn() -> String, mut cond: impl FnMut() -> bool) {
        let end = std::time::Instant::now() + EVENT;
        while !cond() {
            assert!(std::time::Instant::now() < end, "{}", what());
            // real time: event poll: a held write, a slot wait on the clock, or the result of another thread
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The state of a [`Turnstile`].
    #[derive(Default)]
    struct Gate {
        /// The pack writes still to hold: each write that arrives takes one.
        arm: usize,
        /// The writes that are held now.
        held: usize,
        /// Held writes that may go on.
        go: usize,
        /// Held writes that may fail.
        fail: usize,
        /// The held writes that have ended.
        ended: u64,
        /// When set, no write is held.
        open: bool,
    }

    /// A backend that holds the next `n` pack writes after `hold_next(n)`,
    /// on any thread, and passes every other write at once. Its waits are
    /// std condvar events, never the clock.
    struct Turnstile {
        m: Arc<MemShared>,
        st: Mutex<Gate>,
        cv: std::sync::Condvar,
    }

    impl Turnstile {
        fn lock(&self) -> std::sync::MutexGuard<'_, Gate> {
            self.st.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        fn hold_next(&self, n: usize) {
            self.lock().arm += n;
        }

        fn held(&self) -> usize {
            self.lock().held
        }

        fn wait_held(&self, n: usize) {
            wait_for(&|| format!("held writes: {}, wanted {n}", self.held()), || self.held() == n);
        }

        /// One held write goes on (or fails with `NoSpace`, an error that
        /// is not unclear, so the engine does not try it again on the
        /// clock); this returns when that write has ended.
        fn let_one(&self, fail: bool) {
            let mut g = self.lock();
            assert!(g.held > 0, "no write is held");
            let target = g.ended + 1;
            match fail {
                true => g.fail += 1,
                false => g.go += 1,
            }
            self.cv.notify_all();
            while g.ended < target {
                g = self.cv.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }

        /// Ends the hold: each held write goes on, and no later write is
        /// held.
        fn open(&self) {
            let mut g = self.lock();
            g.open = true;
            g.arm = 0;
            drop(g);
            self.cv.notify_all();
        }
    }

    impl storage::SharedPacks for Turnstile {
        fn max_pack(&self) -> u64 {
            self.m.max_pack()
        }
        fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
            let mut g = self.lock();
            if g.open || g.arm == 0 {
                drop(g);
                return self.m.write(name, data);
            }
            g.arm -= 1;
            g.held += 1;
            self.cv.notify_all();
            let fail = loop {
                if g.open {
                    break false;
                }
                if g.fail > 0 {
                    g.fail -= 1;
                    break true;
                }
                if g.go > 0 {
                    g.go -= 1;
                    break false;
                }
                g = self.cv.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
            };
            g.held -= 1;
            drop(g);
            let r = match fail {
                true => Err(storage::StoreError::with(storage::ErrorKind::NoSpace, "write", "the turnstile fails this write")),
                false => self.m.write(name, data),
            };
            self.lock().ended += 1;
            self.cv.notify_all();
            r
        }
        fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.m.read(name, off, buf)
        }
        fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
            self.m.remove(names)
        }
        fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
            self.m.each(f)
        }
        fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
            self.m.snap_write(name, from)
        }
        fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
            self.m.snap_read(name, off, buf)
        }
        fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
            self.m.snap_each(f)
        }
        fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
            self.m.snap_remove(names)
        }
    }

    /// A hasher (BLAKE3) with a seam for the race test: when armed, the
    /// first digest of an object above 1 MiB (the window of a big-chunk
    /// cut, hashed in its try of the put with `WINDOW` held) waits until
    /// the test lets it go, and keeps the name of its thread.
    #[derive(Default)]
    struct Seam {
        st: Mutex<SeamState>,
        cv: std::sync::Condvar,
    }

    #[derive(Default)]
    struct SeamState {
        armed: bool,
        /// The thread that waits in the seam now.
        held: Option<String>,
        go: bool,
    }

    impl Seam {
        fn lock(&self) -> std::sync::MutexGuard<'_, SeamState> {
            self.st.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
        }

        fn arm(&self) {
            *self.lock() = SeamState { armed: true, ..SeamState::default() };
        }

        fn held(&self) -> Option<String> {
            self.lock().held.clone()
        }

        fn release(&self) {
            self.lock().go = true;
            self.cv.notify_all();
        }
    }

    impl ObjectHasher for Seam {
        fn name(&self) -> &'static str {
            Blake3_256.name()
        }
        fn tag(&self) -> u8 {
            Blake3_256.tag()
        }
        fn digest(&self, data: &[u8]) -> [u8; DIGEST_LEN] {
            if data.len() > SHARED_WINDOW_ABOVE {
                let mut g = self.lock();
                if g.armed {
                    g.armed = false;
                    g.held = std::thread::current().name().map(str::to_string);
                    while !g.go {
                        g = self.cv.wait(g).unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                }
            }
            Blake3_256.digest(data)
        }
        fn stream(&self) -> Box<dyn object_core::hash::StreamDigest> {
            Blake3_256.stream()
        }
    }

    /// A store clock that passes each call to a `ManualClock`, and keeps the
    /// names of the threads whose wait in slices ended (the drop of a
    /// `SliceScope`: a cut whose wait for a free slot ended).
    struct EndClock {
        clock: Arc<storage_engine::ManualClock>,
        ends: Mutex<Vec<String>>,
    }

    impl storage_engine::Clock for EndClock {
        fn now(&self) -> std::time::Duration {
            self.clock.now()
        }
        fn sleep(&self, d: std::time::Duration) {
            self.clock.sleep(d);
        }
        fn slice(&self, left: std::time::Duration, s: storage_engine::InScope) -> std::time::Duration {
            self.clock.slice(left, s)
        }
        fn wait_ends(&self, s: storage_engine::InScope) {
            self.clock.wait_ends(s);
            let name = std::thread::current().name().unwrap_or("unnamed").to_string();
            self.ends.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(name);
        }
        fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
            self.clock.track(name)
        }
    }

    /// A front with the profile 1/2/4 MiB on a [`Turnstile`] and an
    /// [`EndClock`]. Its drop ends every hold, so no thread of a failed test
    /// keeps `WINDOW` for the other tests.
    struct Big {
        gate: Arc<Turnstile>,
        seam: &'static Seam,
        clock: Arc<EndClock>,
        s: Arc<ChunkStore>,
        _dir: tempfile::TempDir,
    }

    impl Big {
        fn new(t: storage_engine::Tuning) -> Big {
            let dir = tempfile::tempdir().unwrap();
            let m = Arc::new(MemShared::new());
            let gate = Arc::new(Turnstile { m: m.clone(), st: Mutex::new(Gate::default()), cv: std::sync::Condvar::new() });
            let mut st = storage_engine::Store::new(gate.clone(), m, dir.path().join("scratch"));
            st.t = t;
            let clock = Arc::new(EndClock { clock: storage_engine::ManualClock::new(), ends: Mutex::new(Vec::new()) });
            st.clock = clock.clone();
            let seam: &'static Seam = Box::leak(Box::default());
            let profile = ChunkProfile::new(MIB as u32, 2 * MIB as u32, 4 * MIB as u32).unwrap();
            let s = Arc::new(ChunkStore::new(st, Options { profile, hasher: seam, ..Options::default() }).unwrap());
            Big { gate, seam, clock, s, _dir: dir }
        }

        fn manual(&self) -> &storage_engine::ManualClock {
            &self.clock.clock
        }

        /// True while the thread `name` waits in slices of the clock.
        fn waits(&self, name: &str) -> bool {
            self.manual().describe().contains(&format!("{name} until"))
        }

        fn wait_on_clock(&self, name: &str) {
            wait_for(&|| format!("{name} does not wait on the clock: {}", self.manual().describe()), || self.waits(name));
        }

        /// Fills `n` large slots with held uploads. With background uploads
        /// the puts return at once, and the upload threads wait in the
        /// turnstile.
        fn fill_large(&self, n: usize, seed: u64) -> Vec<Vec<u8>> {
            self.gate.hold_next(n);
            let data: Vec<Vec<u8>> = (0..n as u64).map(|k| noise(3 * MIB / 2, seed + k)).collect();
            for d in &data {
                self.s.put(d).unwrap();
            }
            self.gate.wait_held(n);
            data
        }

        /// A file of `data` through a `FileWriter` on a new thread named
        /// `name`, in the hand-back scope `hand_back`. The thread gives the
        /// result and the time of the clock when it returned. The second
        /// value counts the copies of the window of the writer.
        fn cut(&self, name: &str, data: Vec<u8>, hand_back: Option<std::time::Duration>) -> (Cut, Arc<std::sync::atomic::AtomicU64>) {
            let w = FileWriter::new();
            let copies = w.window_copies.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let (s, clock) = (self.s.clone(), self.clock.clone());
            let h = std::thread::Builder::new()
                .name(name.to_string())
                .spawn(move || {
                    let _scope = storage_engine::HandBack::enter(hand_back);
                    let mut w = w;
                    let got = (|| {
                        for part in data.chunks(MIB) {
                            w.write(&s, part)?;
                        }
                        w.finish(&s)
                    })();
                    tx.send((got, storage_engine::Clock::now(&*clock))).ok();
                })
                .unwrap();
            (Cut { rx, h: Some(h) }, copies)
        }
    }

    impl Drop for Big {
        fn drop(&mut self) {
            self.gate.open();
            self.seam.release();
        }
    }

    /// A cut on its own thread.
    struct Cut {
        rx: std::sync::mpsc::Receiver<(Result<ObjectId>, std::time::Duration)>,
        h: Option<std::thread::JoinHandle<()>>,
    }

    impl Cut {
        /// The result, when the cut returns within `EVENT` of real time.
        fn wait(&mut self) -> Option<(Result<ObjectId>, std::time::Duration)> {
            // real time: watchdog: the bound of the result of a cut on its own thread
            let got = self.rx.recv_timeout(EVENT).ok();
            if got.is_some() {
                self.h.take().map(std::thread::JoinHandle::join);
            }
            got
        }
    }

    /// ENG-02, D-08 (the claim step): the large slots are full, and a
    /// big-chunk cut waits before its copy. One held large upload fails. The
    /// cut takes that pack, uploads it again on its own thread (no hold is
    /// armed then), and then stores its chunk, with no move of the clock.
    /// The uploads of the large packs run on the threads of the puts here
    /// (no background uploads), so the error of the failed upload goes to its
    /// put and no error is kept for a later put. Each object and the file
    /// read back.
    #[test]
    fn a_big_chunk_cut_uploads_a_failed_large_pack_again_and_ends() {
        let r = Big::new(storage_engine::Tuning { large_seals_in_flight: Some(2), background_uploads: false, ..storage_engine::Tuning::default() });
        r.gate.hold_next(2);
        let filled: Vec<Vec<u8>> = (0..2).map(|k| noise(3 * MIB / 2, 200 + k)).collect();
        let helpers: Vec<_> = filled
            .iter()
            .map(|d| {
                let (s, d) = (r.s.clone(), d.clone());
                std::thread::spawn(move || s.put(&d))
            })
            .collect();
        r.gate.wait_held(2);
        let data = noise(BIG_FILE, 210);
        let (mut cut, _) = r.cut("cut", data.clone(), None);
        r.wait_on_clock("cut");
        let t = r.manual().now();
        r.gate.let_one(true);
        let Some((got, at)) = cut.wait() else {
            panic!("the cut did not end after the large upload failed: it did not upload the failed pack again ({})", r.manual().describe());
        };
        let key = got.unwrap_or_else(|e| panic!("the cut gave {e:?} at {at:?}"));
        assert_eq!(at, t, "the clock moved");
        r.gate.open();
        let results: Vec<_> = helpers.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|g| g.is_err()).count(), 1, "the put whose upload failed gives its error: {results:?}");
        r.s.sync().unwrap();
        let mut rd = FileReader::open(&r.s, key).unwrap();
        assert!(rd.read(&r.s, 0, data.len()).unwrap() == data, "the file reads back");
        for d in &filled {
            assert!(r.s.read(&Blake3_256.id(d)).unwrap() == *d, "an object of a held upload reads back");
        }
    }

    /// D70-06-2, the default tuning (background uploads): the large slots
    /// are full, and a big-chunk cut waits before its copy. One held large
    /// upload fails; its error is kept for the next put or flush of the
    /// writer (#801). The cut takes the failed pack and uploads it again (no
    /// hold is armed then), with no move of the clock. Its next try then
    /// gives the kept error once, so this cut fails; it is not the busy
    /// result. The pack is durable: each object of the held uploads reads
    /// back, and a new cut of the same data stores the file.
    #[test]
    fn with_background_uploads_a_cut_that_uploads_a_failed_pack_again_gets_the_kept_error_once() {
        let r = Big::new(storage_engine::Tuning { large_seals_in_flight: Some(2), ..storage_engine::Tuning::default() });
        let filled = r.fill_large(2, 700);
        let data = noise(BIG_FILE, 710);
        let (mut cut, _) = r.cut("cut", data.clone(), None);
        r.wait_on_clock("cut");
        let t = r.manual().now();
        r.gate.let_one(true);
        let Some((got, at)) = cut.wait() else {
            panic!("the cut did not end after the large upload failed ({})", r.manual().describe());
        };
        assert_eq!(at, t, "the clock moved");
        let e = got.expect_err("the cut did not get the kept error of the failed upload");
        assert!(!crate::is_store_busy(&e), "the cut gave the busy result {e:?}: it must give the kept error of the upload");
        r.gate.open();
        r.s.sync().unwrap();
        for d in &filled {
            assert!(r.s.read(&Blake3_256.id(d)).unwrap() == *d, "an object of a held upload reads back");
        }
        let (mut again, _) = r.cut("cut-again", data.clone(), None);
        let Some((got, at)) = again.wait() else {
            panic!("the second cut did not end ({})", r.manual().describe());
        };
        let key = got.unwrap_or_else(|e| panic!("the second cut gave {e:?} at {at:?}"));
        r.s.sync().unwrap();
        let mut rd = FileReader::open(&r.s, key).unwrap();
        assert!(rd.read(&r.s, 0, data.len()).unwrap() == data, "the file reads back");
    }

    /// ENG-02, D-08 (the pre-wait): while the large slots stay full, the cut
    /// copies its window only once. Here an ordinary upload of the writer
    /// ends first (an event that frees no large slot), and then one large
    /// upload ends. A loop with no pre-wait copies the window at its first
    /// try, and again after each event.
    #[test]
    fn a_big_chunk_cut_copies_the_window_once_while_the_large_slots_stay_full() {
        let r = Big::new(storage_engine::Tuning { pack_objects: 1, large_seals_in_flight: Some(2), ..storage_engine::Tuning::default() });
        let filled = r.fill_large(2, 300);
        let data = noise(BIG_FILE, 310);
        let (mut cut, copies) = r.cut("cut", data.clone(), None);
        r.wait_on_clock("cut");
        let events = r.s.slot_events().unwrap();
        // The second small put seals the first in a pack of its own kind and
        // uploads it on this thread: an event of the slot wait.
        for k in 0..2 {
            r.s.put(&noise(1500, 320 + k)).unwrap();
        }
        assert!(r.s.slot_events().unwrap() > events, "the upload of the ordinary pack did not end");
        r.gate.let_one(false);
        let Some((got, at)) = cut.wait() else {
            panic!("the cut did not end after a large upload ended ({})", r.manual().describe());
        };
        let key = got.unwrap_or_else(|e| panic!("the cut gave {e:?} at {at:?}"));
        assert_eq!(copies.load(std::sync::atomic::Ordering::Relaxed), 1, "the cut copied its window more than once while the large slots stayed full");
        r.gate.open();
        r.s.sync().unwrap();
        let mut rd = FileReader::open(&r.s, key).unwrap();
        assert!(rd.read(&r.s, 0, data.len()).unwrap() == data, "the file reads back");
        for d in &filled {
            assert!(r.s.read(&Blake3_256.id(d)).unwrap() == *d, "an object of a held upload reads back");
        }
    }

    /// ENG-02, D-08 (one `SlotWait` for the cut step) and RESEARCH Pitfall 7:
    /// one large slot, held. Two big-chunk cuts of one front wait for it in a
    /// hand-back scope of 10 s from 0 s. At 6 s the held upload ends. One cut
    /// takes the slot (its upload is held); the other cut had left its wait
    /// for the free slot (the seam keeps the first try until then), so its
    /// try finds no slot and it waits for an event. Then an upload of a pack
    /// of many objects ends (an event that frees no large slot), so the cut
    /// that lost makes one more pass of its loop. It gives the busy result
    /// not before 10 s and at most one step after, counted from its first
    /// wait, not at 16 s.
    #[test]
    fn two_big_chunk_cuts_that_race_for_one_large_slot_count_the_hand_back_from_their_first_wait() {
        const HAND_BACK: std::time::Duration = std::time::Duration::from_secs(10);
        const FREE_AT: std::time::Duration = std::time::Duration::from_secs(6);
        let r = Big::new(storage_engine::Tuning { pack_objects: 1, large_seals_in_flight: Some(1), ..storage_engine::Tuning::default() });
        r.fill_large(1, 400);
        let names = ["cut-1", "cut-2"];
        let data: Vec<Vec<u8>> = (0..2).map(|k| noise(BIG_FILE, 410 + k)).collect();
        let mut cuts: Vec<Cut> = names.iter().zip(&data).map(|(n, d)| r.cut(n, d.clone(), Some(HAND_BACK)).0).collect();
        for n in names {
            r.wait_on_clock(n);
        }
        let t0 = r.manual().now();
        for _ in 0..FREE_AT.as_secs() {
            r.manual().advance(STEP);
        }
        let yields = r.s.slot_yields();
        r.seam.arm();
        r.clock.ends.lock().unwrap().clear();
        // The upload of the cut that takes the slot is held.
        r.gate.hold_next(1);
        r.gate.let_one(false);
        wait_for(&|| "no cut tried its put".to_string(), || r.seam.held().is_some());
        let first = r.seam.held().unwrap();
        let (w, l) = if first == names[0] { (0, 1) } else { (1, 0) };
        // The other cut left its wait for the free slot: it waits for WINDOW.
        wait_for(&|| format!("{} did not leave its wait for the free slot", names[l]), || r.clock.ends.lock().unwrap().iter().any(|e| e == names[l]));
        r.seam.release();
        let Some((won, won_at)) = cuts[w].wait() else {
            panic!("{} did not store its chunk", names[w]);
        };
        r.gate.wait_held(1);
        // The cut that lost waits for an event.
        r.wait_on_clock(names[l]);
        r.clock.ends.lock().unwrap().clear();
        // The second small put seals the first in a pack of its own kind and
        // uploads it on this thread: an event, and no large slot is free.
        for k in 0..2 {
            r.s.put(&noise(1500, 420 + k)).unwrap();
        }
        wait_for(&|| format!("{} did not see the event", names[l]), || r.clock.ends.lock().unwrap().iter().any(|e| e == names[l]));
        r.wait_on_clock(names[l]);
        let mut back = None;
        for _ in 0..(2 * HAND_BACK + 2 * STEP).as_secs() {
            if !r.waits(names[l]) {
                back = cuts[l].wait();
                if back.is_some() {
                    break;
                }
            }
            r.manual().advance(STEP);
        }
        let (lost, lost_at) = back.unwrap_or_else(|| panic!("{} did not hand back: {}", names[l], r.manual().describe()));
        let yielded = r.s.slot_yields() - yields;
        let key = won.unwrap_or_else(|e| panic!("{} gave {e:?} at {won_at:?}", names[w]));
        assert_eq!(won_at, t0 + FREE_AT, "{} stored its chunk at {won_at:?}", names[w]);
        let e = lost.expect_err("the cut that lost the race stored its chunk");
        assert!(crate::is_store_busy(&e), "{} gave {e:?}: it must give the busy result", names[l]);
        let at = lost_at - t0;
        assert!(at >= HAND_BACK && at <= HAND_BACK + STEP, "{} handed back at {at:?}: the hand-back counts from its first wait at 0 s, so it is at {HAND_BACK:?}", names[l]);
        assert_eq!(yielded, 1, "one cut handed back");
        r.gate.open();
        r.s.sync().unwrap();
        let mut rd = FileReader::open(&r.s, key).unwrap();
        assert!(rd.read(&r.s, 0, data[w].len()).unwrap() == data[w], "the file of the cut that won reads back");
    }

    /// ENG-02 / SC3, D-08 step 5: a cut whose try finds no slot lets `WINDOW`
    /// go before it waits for the next event. One large slot, held; the cut
    /// waits for it. The held upload ends, and the cut leaves its wait; the
    /// seam keeps its try (with `WINDOW` held) until a put of the test has
    /// taken the slot again. The try then finds no slot, and the cut waits
    /// on the clock: `WINDOW` must be free then. When the hold ends, the cut
    /// ends and the file reads back.
    #[test]
    fn window_is_free_while_a_cut_waits_after_a_try_that_found_no_slot() {
        let r = Big::new(storage_engine::Tuning { large_seals_in_flight: Some(1), ..storage_engine::Tuning::default() });
        let mut filled = r.fill_large(1, 600);
        let data = noise(BIG_FILE, 610);
        let (mut cut, copies) = r.cut("cut", data.clone(), None);
        r.wait_on_clock("cut");
        r.seam.arm();
        r.gate.let_one(false);
        wait_for(&|| "the cut did not try its put".to_string(), || r.seam.held().is_some());
        // A put of the test takes the free slot; its upload is held.
        filled.extend(r.fill_large(1, 620));
        r.seam.release();
        wait_for(&|| format!("the cut does not wait for an event after its try: {}", r.manual().describe()), || r.waits("cut") && copies.load(std::sync::atomic::Ordering::Relaxed) == 1);
        wait_for(&|| "WINDOW is held while the cut waits for an event after a try that found no slot".to_string(), || WINDOW.try_lock().is_ok());
        r.gate.open();
        let Some((got, at)) = cut.wait() else {
            panic!("the cut did not end after the hold ended ({})", r.manual().describe());
        };
        let key = got.unwrap_or_else(|e| panic!("the cut gave {e:?} at {at:?}"));
        r.s.sync().unwrap();
        let mut rd = FileReader::open(&r.s, key).unwrap();
        assert!(rd.read(&r.s, 0, data.len()).unwrap() == data, "the file reads back");
        for d in &filled {
            assert!(r.s.read(&Blake3_256.id(d)).unwrap() == *d, "an object of a held upload reads back");
        }
    }

    /// ENG-01 on the `WINDOW` path, RESEARCH Pitfall 7: the large slots stay
    /// full and no upload ends. A big-chunk cut gives the busy result not
    /// before the stall limit (60 s) and at most one step after it, and the
    /// stall counts once on `busy.slot_wait`.
    #[test]
    fn a_big_chunk_cut_gives_busy_not_before_the_stall_limit_with_no_progress() {
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
        let r = Big::new(storage_engine::Tuning { large_seals_in_flight: Some(2), ..storage_engine::Tuning::default() });
        r.fill_large(2, 500);
        let busy = r.s.busy_counters().snapshot().slot_wait;
        let (mut cut, _) = r.cut("cut", noise(BIG_FILE, 510), None);
        r.wait_on_clock("cut");
        let t0 = r.manual().now();
        let mut back = None;
        for _ in 0..(LIMIT + 2 * STEP).as_secs() {
            if !r.waits("cut") {
                back = cut.wait();
                if back.is_some() {
                    break;
                }
            }
            r.manual().advance(STEP);
        }
        let (got, at) = back.unwrap_or_else(|| panic!("the cut did not end at the stall limit: {}", r.manual().describe()));
        let e = got.expect_err("the cut stored its chunk with the large slots full");
        assert!(crate::is_store_busy(&e), "the cut gave {e:?}: it must give the busy result");
        let at = at - t0;
        assert!(at >= LIMIT && at <= LIMIT + STEP, "the cut gave the busy result at {at:?}: the stall limit is {LIMIT:?}");
        assert_eq!(r.s.busy_counters().snapshot().slot_wait, busy + 1, "the stall did not count once on busy.slot_wait");
    }
}


#[cfg(test)]
mod visit_refs_tests {
    use super::*;
    use storage_engine::Refs;

    #[test]
    fn streamed_links_match_decoded_nodes_and_validate_before_callbacks() {
        for level in [0, 1, u8::MAX] {
            let data = encode_node(level, &[
                Entry { id: ObjectId([1; ID_LEN]), len: 4 },
                Entry { id: ObjectId([2; ID_LEN]), len: 0 },
                Entry { id: ObjectId([1; ID_LEN]), len: 9 },
            ]);
            let node = decode_node(&data).unwrap();
            let kind = if level == 0 { K_CHUNK } else { K_SFM };
            let expected: Vec<_> = node.entries.iter().map(|e| (e.id, kind)).collect();
            let mut got = Vec::new();
            SfmRefs.visit_refs(K_SFM, &data, &mut |id, k| {
                got.push((id, k));
                Ok(())
            }).unwrap();
            assert_eq!(got, expected);
            assert_eq!(sfm_refs(&data).unwrap(), expected);
            for n in 0..data.len() {
                assert!(visit_sfm_refs(&data[..n], &mut |_, _| panic!("partial visitor on bad node")).is_err());
            }
        }
        let overflow = encode_node(0, &[
            Entry { id: ObjectId([1; ID_LEN]), len: u64::MAX },
            Entry { id: ObjectId([2; ID_LEN]), len: 1 },
        ]);
        assert!(visit_sfm_refs(&overflow, &mut |_, _| panic!("partial visitor on overflow")).is_err());
        let empty = encode_node(0, &[]);
        assert!(visit_sfm_refs(&empty, &mut |_, _| panic!("empty node has no links")).is_ok());
        let data = encode_node(0, &[Entry { id: ObjectId([1; ID_LEN]), len: 1 }; 3]);
        let mut calls = 0;
        let result = visit_sfm_refs(&data, &mut |_, _| {
            calls += 1;
            Err(storage_engine::Error::Corrupt("visitor failed".into()))
        });
        assert!(result.is_err());
        assert_eq!(calls, 1);
    }
}
