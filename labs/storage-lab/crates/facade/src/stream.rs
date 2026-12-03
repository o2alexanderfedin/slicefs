//! A stream layout over `put` and `get` that any candidate can use.
//!
//! The stream is cut into leaves of [`LEAF`] bytes (the last one is shorter;
//! an empty stream is one empty leaf). The ids are in a tree: a node is an
//! object that holds up to [`FAN`] ids of the level below, one after the
//! other. The length of the stream gives the height of the tree. A write
//! holds at most one batch of leaves and one node per level.

use crate::error::{ErrorKind, Result, StoreError};
use crate::session::{Exec, Session, StreamRef};
use crate::types::{ObjId, Source};

/// The bytes of a leaf.
pub const LEAF: usize = 32 * 1024;
/// The most ids of a node.
pub const FAN: usize = 512;
/// The most leaves that a call holds.
const BATCH: usize = 32;
/// The bytes of an id.
const ID: usize = 33;

/// The number of leaves in one batch, by the limits of the session.
fn batch_len(s: &dyn Session) -> Result<usize> {
    let i = s.info();
    if i.max_object_bytes < LEAF || i.max_batch_bytes < LEAF {
        return Err(StoreError::with(
            ErrorKind::Unsupported,
            "stream",
            "an object limit is below the leaf size",
        ));
    }
    Ok(BATCH
        .min(i.max_batch_items)
        .min(i.max_batch_bytes / LEAF)
        .max(1))
}

/// The number of node levels over the leaves of a stream of this length.
fn height(len: u64) -> u32 {
    let leaves = len.div_ceil(LEAF as u64).max(1);
    let mut h = 0;
    while span(h) / (LEAF as u64) < leaves {
        h += 1;
    }
    h
}

/// The bytes below a full node of level `h` (a leaf is level 0).
fn span(h: u32) -> u64 {
    (FAN as u64).saturating_pow(h).saturating_mul(LEAF as u64)
}

/// Writes a stream. See [`Session::write_stream`].
pub fn write_stream(s: &dyn Session, src: &mut dyn Source) -> Result<StreamRef> {
    let len = src.len();
    let batch = batch_len(s)?;
    let mut buf = vec![0u8; len.min((batch * LEAF) as u64) as usize];
    let mut levels: Vec<Vec<ObjId>> = vec![Vec::new()];
    let mut ids = Vec::new();
    let mut off = 0u64;
    loop {
        let n = (len - off).min(buf.len() as u64) as usize;
        src.read_at(off, &mut buf[..n])?;
        off += n as u64;
        let leaves: Vec<&[u8]> = if n == 0 {
            vec![&[]]
        } else {
            buf[..n].chunks(LEAF).collect()
        };
        s.put(&leaves, &mut ids)?;
        for id in &ids {
            add(s, &mut levels, 0, *id)?;
        }
        if off == len {
            break;
        }
    }
    // Close the open node of each level, from the leaves up.
    let mut l = 0;
    loop {
        if l + 1 == levels.len() && levels[l].len() == 1 {
            return Ok(StreamRef {
                root: levels[l][0],
                len,
            });
        }
        if !levels[l].is_empty() {
            let id = put_node(s, &mut levels[l])?;
            add(s, &mut levels, l + 1, id)?;
        }
        l += 1;
    }
}

/// Adds an id to a level and writes the node when it is full.
fn add(s: &dyn Session, levels: &mut Vec<Vec<ObjId>>, level: usize, id: ObjId) -> Result<()> {
    if level == levels.len() {
        levels.push(Vec::new());
    }
    levels[level].push(id);
    if levels[level].len() == FAN {
        let id = put_node(s, &mut levels[level])?;
        add(s, levels, level + 1, id)?;
    }
    Ok(())
}

/// Writes a node and empties its list.
fn put_node(s: &dyn Session, ids: &mut Vec<ObjId>) -> Result<ObjId> {
    let mut node = Vec::with_capacity(ids.len() * ID);
    for id in ids.drain(..) {
        node.extend_from_slice(&id.0);
    }
    let mut out = Vec::new();
    s.put(&[&node], &mut out)?;
    out.first()
        .copied()
        .ok_or_else(|| StoreError::new(ErrorKind::Io, "stream.put_node"))
}

/// Reads a node.
fn get_node(s: &dyn Session, id: &ObjId) -> Result<Vec<ObjId>> {
    let mut ids = Vec::new();
    s.get(&[*id], Exec::Auto, &mut |_, d| {
        let d = d.ok_or_else(|| StoreError::new(ErrorKind::NotFound, "stream.node"))?;
        let (list, rest) = d.as_chunks::<ID>();
        if !rest.is_empty() || list.is_empty() || list.len() > FAN {
            return Err(StoreError::new(ErrorKind::Corrupt, "stream.node"));
        }
        ids.extend(list.iter().map(|c| ObjId(*c)));
        Ok(())
    })?;
    Ok(ids)
}

/// Reads a part of a stream. See [`Session::read_stream`].
pub fn read_stream(s: &dyn Session, r: &StreamRef, off: u64, buf: &mut [u8]) -> Result<usize> {
    if off >= r.len || buf.is_empty() {
        return Ok(0);
    }
    let n = (r.len - off).min(buf.len() as u64) as usize;
    let mut want = Want {
        off,
        buf: &mut buf[..n],
        len: r.len,
        batch: batch_len(s)?,
    };
    let h = height(r.len);
    if h == 0 {
        want.leaves(s, &[r.root], 0)?;
    } else {
        want.node(s, &r.root, h, 0)?;
    }
    Ok(n)
}

/// The wanted part of a stream.
struct Want<'a> {
    off: u64,
    buf: &'a mut [u8],
    len: u64,
    batch: usize,
}

impl Want<'_> {
    /// Copies the wanted parts of the leaves `ids`, which start at `base`.
    fn leaves(&mut self, s: &dyn Session, ids: &[ObjId], base: u64) -> Result<()> {
        for (k, ids) in ids.chunks(self.batch).enumerate() {
            let base = base + (k * self.batch * LEAF) as u64;
            s.get(ids, Exec::Auto, &mut |i, d| {
                let d = d.ok_or_else(|| StoreError::new(ErrorKind::NotFound, "stream.leaf"))?;
                let start = base + (i * LEAF) as u64;
                if d.len() as u64 != (self.len - start).min(LEAF as u64) {
                    return Err(StoreError::new(ErrorKind::Corrupt, "stream.leaf"));
                }
                let from = start.max(self.off);
                let to = (start + d.len() as u64).min(self.off + self.buf.len() as u64);
                if from < to {
                    self.buf[(from - self.off) as usize..(to - self.off) as usize]
                        .copy_from_slice(&d[(from - start) as usize..(to - start) as usize]);
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Copies the wanted part below a node of level `h` that starts at
    /// `base`.
    fn node(&mut self, s: &dyn Session, id: &ObjId, h: u32, base: u64) -> Result<()> {
        let ids = get_node(s, id)?;
        let child = span(h - 1);
        let end = self.off + self.buf.len() as u64;
        let first = (self.off.saturating_sub(base) / child) as usize;
        let last = ((end - base).div_ceil(child) as usize).min(FAN);
        let Some(ids) = ids.get(first..last.min(node_len(self.len, h, base))) else {
            return Err(StoreError::new(ErrorKind::Corrupt, "stream.node"));
        };
        let base = base + first as u64 * child;
        if h == 1 {
            return self.leaves(s, ids, base);
        }
        for (i, id) in ids.iter().enumerate() {
            self.node(s, id, h - 1, base + i as u64 * child)?;
        }
        Ok(())
    }
}

/// How many ids the node of level `h` at `base` has.
fn node_len(len: u64, h: u32, base: u64) -> usize {
    ((len - base).div_ceil(span(h - 1)) as usize).min(FAN)
}

/// Gives every id of a stream. See [`Session::stream_objects`].
pub fn stream_objects(
    s: &dyn Session,
    r: &StreamRef,
    f: &mut dyn FnMut(&ObjId) -> Result<()>,
) -> Result<()> {
    walk(s, &r.root, height(r.len), 0, r.len, f)
}

fn walk(
    s: &dyn Session,
    id: &ObjId,
    h: u32,
    base: u64,
    len: u64,
    f: &mut dyn FnMut(&ObjId) -> Result<()>,
) -> Result<()> {
    f(id)?;
    if h == 0 {
        return Ok(());
    }
    let ids = get_node(s, id)?;
    if ids.len() != node_len(len, h, base) {
        return Err(StoreError::new(ErrorKind::Corrupt, "stream.node"));
    }
    for (i, id) in ids.iter().enumerate() {
        walk(s, id, h - 1, base + i as u64 * span(h - 1), len, f)?;
    }
    Ok(())
}
