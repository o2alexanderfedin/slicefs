//! The node byte format, part of store format 8 (`docs/design/store-format.md`).
//!
//! Header: `NODE_MAGIC` (4 bytes), rule version `u8` (`RULE_VERSION`),
//! level `u8`, entry count `u32` LE.
//! Leaf entry (level 0): klen `u16` LE, vlen `u16` LE, key, value.
//! Internal entry (level > 0): klen `u16` LE, key (the last key of the
//! child), child `ObjectId` (`ID_LEN` bytes), subtree entry count `u64` LE.

use crate::{Config, Error, Result, NODE_HEADER, NODE_MAGIC, RULE_VERSION};
use crate::cache::{Cached, Ctx};
use chunk_store::{ObjectId, ID_LEN};
use std::sync::Arc;

/// One entry of an internal node: a child node and what it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Child {
    /// The last (largest) key under the child.
    pub last_key: Vec<u8>,
    /// The child node.
    pub id: ObjectId,
    /// Leaf entries under the child.
    pub count: u64,
}

/// A decoded node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Node {
    Leaf(Vec<(Vec<u8>, Vec<u8>)>),
    Internal { level: u8, children: Vec<Child> },
}

impl Node {
    pub fn level(&self) -> u8 {
        match self {
            Node::Leaf(_) => 0,
            Node::Internal { level, .. } => *level,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Node::Leaf(e) => e.len(),
            Node::Internal { children, .. } => children.len(),
        }
    }

    fn first_key(&self) -> Option<&[u8]> {
        match self {
            Node::Leaf(e) => e.first().map(|(k, _)| k.as_slice()),
            Node::Internal { children, .. } => children.first().map(|c| c.last_key.as_slice()),
        }
    }

    fn last_key(&self) -> Option<&[u8]> {
        match self {
            Node::Leaf(e) => e.last().map(|(k, _)| k.as_slice()),
            Node::Internal { children, .. } => children.last().map(|c| c.last_key.as_slice()),
        }
    }
}

/// Encoded bytes of a leaf entry.
pub(crate) fn leaf_entry_len(klen: usize, vlen: usize) -> usize {
    4 + klen + vlen
}

/// Encoded bytes of an internal entry.
pub(crate) fn internal_entry_len(klen: usize) -> usize {
    2 + klen + ID_LEN + 8
}

fn header(level: u8, count: usize, cap: usize) -> Vec<u8> {
    let mut b = Vec::with_capacity(cap);
    b.extend_from_slice(&NODE_MAGIC);
    b.push(RULE_VERSION);
    b.push(level);
    b.extend_from_slice(&(count as u32).to_le_bytes());
    b
}

/// The bytes of a leaf. The caller keeps keys and values within the
/// limits (the builder checks them).
pub(crate) fn encode_leaf(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
    let cap = NODE_HEADER + entries.iter().map(|(k, v)| leaf_entry_len(k.len(), v.len())).sum::<usize>();
    let mut b = header(0, entries.len(), cap);
    for (k, v) in entries {
        b.extend_from_slice(&(k.len() as u16).to_le_bytes());
        b.extend_from_slice(&(v.len() as u16).to_le_bytes());
        b.extend_from_slice(k);
        b.extend_from_slice(v);
    }
    b
}

/// The bytes of an internal node at `level` (at least 1).
pub(crate) fn encode_internal(level: u8, children: &[Child]) -> Vec<u8> {
    let cap = NODE_HEADER + children.iter().map(|c| internal_entry_len(c.last_key.len())).sum::<usize>();
    let mut b = header(level, children.len(), cap);
    for c in children {
        b.extend_from_slice(&(c.last_key.len() as u16).to_le_bytes());
        b.extend_from_slice(&c.last_key);
        b.extend_from_slice(&c.id.0);
        b.extend_from_slice(&c.count.to_le_bytes());
    }
    b
}

fn corrupt(what: &str) -> Error {
    Error::Corrupt(format!("prolly node: {what}"))
}

/// A bounds-checked reader over node bytes.
#[derive(Clone, Copy)]
struct Input<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).ok_or_else(|| corrupt("length overflow"))?;
        let s = self.b.get(self.at..end).ok_or_else(|| corrupt("entry runs past the end"))?;
        self.at = end;
        Ok(s)
    }

    fn u16(&mut self) -> Result<usize> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]) as usize)
    }

    fn key(&mut self, cfg: &Config) -> Result<&'a [u8]> {
        let klen = self.u16()?;
        if klen > cfg.max_key() {
            return Err(corrupt("key above the config's max_key"));
        }
        if internal_entry_len(klen) > cfg.max_entry() {
            return Err(corrupt("entry above the config's max_entry"));
        }
        self.take(klen)
    }
}

/// An entry borrowed from a serialized node. No key or value is copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryRef<'a> {
    Leaf { key: &'a [u8], value: &'a [u8] },
    Internal { last_key: &'a [u8], id: ObjectId, count: u64 },
}

/// One bounds-checked entry parser shared by the owning decoder and the
/// borrowed reference reader. A count is validated before allocation.
#[derive(Clone, Copy)]
struct NodeInput<'a> {
    input: Input<'a>,
    cfg: Config,
    level: u8,
    remaining: usize,
    previous: Option<&'a [u8]>,
}

impl<'a> NodeInput<'a> {
    fn new(bytes: &'a [u8], cfg: &Config) -> Result<Self> {
        if bytes.len() < NODE_HEADER {
            return Err(corrupt("shorter than the header"));
        }
        if bytes.len() > cfg.node_max() {
            return Err(corrupt("node above the config's node_max"));
        }
        if bytes[..4] != NODE_MAGIC {
            return Err(corrupt("wrong magic"));
        }
        if bytes[4] != RULE_VERSION {
            return Err(Error::RuleVersion { found: bytes[4] });
        }
        let level = bytes[5];
        let count = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]) as usize;
        let remaining = bytes.len() - NODE_HEADER;
        let smallest = if level == 0 { leaf_entry_len(0, 0) } else { internal_entry_len(0) };
        if count > remaining / smallest {
            return Err(corrupt("count does not fit in the bytes"));
        }
        if level > 0 && count == 0 {
            return Err(corrupt("internal node with no entries"));
        }
        Ok(Self {
            input: Input { b: bytes, at: NODE_HEADER },
            cfg: *cfg,
            level,
            remaining: count,
            previous: None,
        })
    }

    fn next_entry(&mut self) -> Result<Option<EntryRef<'a>>> {
        if self.remaining == 0 {
            if self.input.at != self.input.b.len() {
                return Err(corrupt("bytes after the last entry"));
            }
            return Ok(None);
        }
        let r = &mut self.input;
        let cfg = &self.cfg;
        let (key, entry) = if self.level == 0 {
            let klen = r.u16()?;
            let vlen = r.u16()?;
            if klen > cfg.max_key() {
                return Err(corrupt("key above the config's max_key"));
            }
            if leaf_entry_len(klen, vlen) > cfg.max_entry() {
                return Err(corrupt("entry above the config's max_entry"));
            }
            let key = r.take(klen)?;
            let value = r.take(vlen)?;
            (key, EntryRef::Leaf { key, value })
        } else {
            let last_key = r.key(cfg)?;
            let id = <[u8; ID_LEN]>::try_from(r.take(ID_LEN)?).map_err(|_| corrupt("bad child id"))?;
            let c = r.take(8)?;
            let count = u64::from_le_bytes(c.try_into().expect("eight bytes"));
            (last_key, EntryRef::Internal { last_key, id: ObjectId(id), count })
        };
        if self.previous.is_some_and(|p| p >= key) {
            return Err(corrupt("keys not strictly ascending"));
        }
        self.previous = Some(key);
        self.remaining -= 1;
        Ok(Some(entry))
    }
}

/// Decodes node bytes using the same parser as a borrowed node view. The
/// allocation sizes are bounded by the checked header and the input length.
pub(crate) fn decode(bytes: &[u8], cfg: &Config) -> Result<Node> {
    let mut r = NodeInput::new(bytes, cfg)?;
    if r.level == 0 {
        let mut entries = Vec::with_capacity(r.remaining);
        while let Some(entry) = r.next_entry()? {
            let EntryRef::Leaf { key, value } = entry else { unreachable!("leaf node") };
            entries.push((key.to_vec(), value.to_vec()));
        }
        Ok(Node::Leaf(entries))
    } else {
        let mut children = Vec::with_capacity(r.remaining);
        while let Some(entry) = r.next_entry()? {
            let EntryRef::Internal { last_key, id, count } = entry else { unreachable!("internal node") };
            children.push(Child { last_key: last_key.to_vec(), id, count });
        }
        Ok(Node::Internal { level: r.level, children })
    }
}

/// A fully validated, borrowed node under the largest reader limits.
/// Replaying its entries does not copy keys/values or allocate a node.
pub struct NodeView<'a> {
    input: NodeInput<'a>,
}

impl<'a> NodeView<'a> {
    pub fn level(&self) -> u8 {
        self.input.level
    }

    pub fn len(&self) -> usize {
        self.input.remaining
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Entries in key order. The same parser is used for validation and
    /// replay; the buffer is immutable and has already passed validation.
    pub fn entries(&self) -> impl Iterator<Item = EntryRef<'a>> {
        let mut r = self.input;
        std::iter::from_fn(move || r.next_entry().expect("validated node"))
    }
}

/// Validates the entire node before exposing borrowed entries, including
/// key order and trailing bytes. Unknown format/rule versions are errors.
pub fn parse_view(bytes: &[u8]) -> Result<NodeView<'_>> {
    let input = NodeInput::new(bytes, &Config::READ)?;
    let mut validate = input;
    while validate.next_entry()?.is_some() {}
    Ok(NodeView { input })
}

/// A node loaded through a `Ctx`: the decoded node, its encoded length, and
/// whether the cache gave it.
/// A node, as far as a reader of links needs it (see [`parse`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    /// The entries of a leaf: key and value, in ascending key order.
    Leaf(Vec<(Vec<u8>, Vec<u8>)>),
    /// The children of an internal node, in key order, and the level of the
    /// node (1 and up).
    Internal { level: u8, children: Vec<ObjectId> },
}

/// Parses the bytes of a node under the largest limits (`Config::READ`).
/// Total: bytes that are no node give `Err`, and nothing is allocated for a
/// count that the length cannot hold. For the collector's `Refs`, which
/// reads bytes of a shared store that another machine wrote.
pub fn parse(bytes: &[u8]) -> Result<Parsed> {
    Ok(match decode(bytes, &Config::READ)? {
        Node::Leaf(entries) => Parsed::Leaf(entries),
        Node::Internal { level, children } => Parsed::Internal { level, children: children.into_iter().map(|c| c.id).collect() },
    })
}

pub(crate) struct Loaded {
    pub node: Arc<Node>,
    pub bytes: usize,
    pub hit: bool,
}

/// The largest key and the largest encoded entry of a node (what a config
/// checks entry by entry in `decode`).
fn limits(node: &Node) -> (usize, usize) {
    match node {
        Node::Leaf(es) => es.iter().fold((0, 0), |(k, e), (key, v)| {
            (k.max(key.len()), e.max(leaf_entry_len(key.len(), v.len())))
        }),
        Node::Internal { children, .. } => children.iter().fold((0, 0), |(k, e), c| {
            (k.max(c.last_key.len()), e.max(internal_entry_len(c.last_key.len())))
        }),
    }
}

/// A cached node was decoded under some config; the config that asks now
/// may have tighter limits (`apply` writes the old entries again).
fn fits(c: &Cached, cfg: &Config) -> Result<()> {
    if c.bytes > cfg.node_max() {
        return Err(corrupt("node above the config's node_max"));
    }
    if c.max_key > cfg.max_key() {
        return Err(corrupt("key above the config's max_key"));
    }
    if c.max_entry > cfg.max_entry() {
        return Err(corrupt("entry above the config's max_entry"));
    }
    Ok(())
}

/// Gets node `id`: from the cache, else the hash-verified `ChunkStore::read`
/// and `decode` with the limits of `cfg`. `want_level` and `check` run on
/// every load, hit or miss, and a node is inserted into the cache only
/// after they pass.
fn load_with(
    ctx: &Ctx,
    cfg: &Config,
    id: &ObjectId,
    want_level: Option<u8>,
    check: impl FnOnce(&Node) -> Result<()>,
) -> Result<Loaded> {
    let hit = ctx.cache.and_then(|c| c.get(id));
    let was_hit = hit.is_some();
    let cached = match hit {
        Some(c) => {
            fits(&c, cfg)?;
            c
        }
        None => {
            let bytes = ctx.store.read(id)?;
            let node = decode(&bytes, cfg)?;
            let (max_key, max_entry) = limits(&node);
            Cached { node: Arc::new(node), bytes: bytes.len(), max_key, max_entry }
        }
    };
    if let Some(want) = want_level {
        if cached.node.level() != want {
            return Err(Error::Corrupt(format!(
                "prolly node: child at wrong level {} (want {want})",
                cached.node.level()
            )));
        }
        if cached.node.len() == 0 {
            return Err(corrupt("empty child node"));
        }
    }
    check(&cached.node)?;
    if !was_hit {
        if let Some(cache) = ctx.cache {
            cache.insert(*id, cached.clone());
        }
    }
    Ok(Loaded { node: cached.node, bytes: cached.bytes, hit: was_hit })
}

/// Reads (hash-verified) and decodes node `id` with the limits of `cfg`.
/// With `want_level` (a child), the node must be at that level and must
/// not be empty.
pub(crate) fn load(ctx: &Ctx, cfg: &Config, id: &ObjectId, want_level: Option<u8>) -> Result<Loaded> {
    load_with(ctx, cfg, id, want_level, |_| Ok(()))
}

/// Reads and decodes the child `entry` of a node, at `level`, and checks
/// it against the entry: its last key is the entry's key, its first key is
/// above `lo` (the last key of the previous sibling, or the bound of the
/// parent; `None` on the leftmost path), and its leaf entries are the
/// entry's count. With the order inside each node, these keep the keys of
/// a tree in order and its counts true along every loaded path.
pub(crate) fn load_child(ctx: &Ctx, cfg: &Config, level: u8, entry: &Child, lo: Option<&[u8]>) -> Result<Loaded> {
    load_with(ctx, cfg, &entry.id, Some(level), |node| {
        if node.last_key() != Some(entry.last_key.as_slice()) {
            return Err(corrupt("child's last key is not its parent entry's key"));
        }
        if let (Some(lo), Some(first)) = (lo, node.first_key()) {
            if first <= lo {
                return Err(corrupt("child's first key is not above the previous sibling"));
            }
        }
        if node_count(node)? != entry.count {
            return Err(corrupt("child's entry count is not its parent entry's count"));
        }
        Ok(())
    })
}

/// The leaf entries under a node: its entries for a leaf, the checked sum
/// of its children's counts for an internal node.
pub(crate) fn node_count(node: &Node) -> Result<u64> {
    match node {
        Node::Leaf(e) => Ok(e.len() as u64),
        Node::Internal { children, .. } => children
            .iter()
            .try_fold(0u64, |n, c| n.checked_add(c.count))
            .ok_or_else(|| corrupt("subtree count above u64")),
    }
}


#[cfg(test)]
mod borrowed_tests {
    use super::*;

    #[test]
    fn view_agrees_with_owning_decoder_for_valid_and_malformed_nodes() {
        let nodes = [
            encode_leaf(&[(b"a".to_vec(), b"1".to_vec()), (b"bc".to_vec(), b"23".to_vec())]),
            encode_internal(1, &[
                Child { last_key: b"a".to_vec(), id: ObjectId([1; ID_LEN]), count: 1 },
                Child { last_key: b"bc".to_vec(), id: ObjectId([2; ID_LEN]), count: 2 },
            ]),
            encode_leaf(&[]),
            encode_leaf(&[(b"b".to_vec(), vec![]), (b"a".to_vec(), vec![])]),
        ];
        let check = |data: &[u8]| {
            let owned = decode(data, &Config::READ);
            let borrowed = parse_view(data);
            match (owned, borrowed) {
                (Ok(Node::Leaf(entries)), Ok(view)) => {
                    assert_eq!(view.level(), 0);
                    assert_eq!(view.len(), entries.len());
                    for (entry, (key, value)) in view.entries().zip(&entries) {
                        assert_eq!(entry, EntryRef::Leaf { key, value });
                    }
                }
                (Ok(Node::Internal { level, children }), Ok(view)) => {
                    assert_eq!(view.level(), level);
                    assert_eq!(view.len(), children.len());
                    for (entry, child) in view.entries().zip(&children) {
                        assert_eq!(entry, EntryRef::Internal { last_key: &child.last_key, id: child.id, count: child.count });
                    }
                }
                (Err(a), Err(b)) => assert_eq!(a.to_string(), b.to_string()),
                _ => panic!("view disagrees with decode"),
            }
        };
        for node in nodes {
            check(&node);
            for n in 0..node.len() {
                check(&node[..n]);
            }
            for at in 0..node.len() {
                let mut changed = node.clone();
                changed[at] ^= 0xff;
                check(&changed);
            }
            let mut extended = node;
            extended.push(0);
            check(&extended);
        }
    }
}
