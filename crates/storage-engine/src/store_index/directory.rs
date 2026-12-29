//! Experimental content-addressed v2 shard directory (#714, #715).
//!
//! The production collector still publishes v1. This module supplies a
//! bounded, sparse directory builder and verified point reads; publication,
//! retention/mark-and-sweep and rolling upgrades are deliberately separate
//! gates. Node values use an independent advisory namespace that old GC
//! ignores. No pack, snapshot, or format-11 store bytes are changed.

use super::{NAME_BYTES, SHARD_BYTES, Shard, put_name, take_name};
use crate::error::{Result, bad, corrupt};
use crate::store::Store;
use object_core::ObjectId;
use storage::{ErrorKind, PACK_KEY, Space, swap_sure};

const VERSION: u8 = 2;
const MAGIC: &[u8; 8] = b"slfsdir1";
const HEADER: usize = 8 + 1 + 1 + 8 + 2;
const REF_BYTES: usize = PACK_KEY + 4;
const STRIDE: u8 = 7;
const MAX_BITS: u8 = 32;
const MAX_NODE: usize = 16 << 10;
/// The immutable directory-node values; not manifest or delta keys.
pub const NODE_PREFIX: &str = "n-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NodeRef {
    id: ObjectId,
    len: u32,
}

impl NodeRef {
    fn key(self) -> String {
        format!("{NODE_PREFIX}{}", self.id)
    }

    fn encode(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.id.0);
        out.extend_from_slice(&self.len.to_be_bytes());
    }

    fn decode(b: &[u8]) -> Option<Self> {
        if b.len() != REF_BYTES {
            return None;
        }
        let id = ObjectId(b[..PACK_KEY].try_into().ok()?);
        let len = u32::from_be_bytes(b[PACK_KEY..].try_into().ok()?);
        (id.0 != [0; PACK_KEY] && (HEADER..=MAX_NODE).contains(&(len as usize))).then_some(Self { id, len })
    }
}

/// An immutable directory root. This is the proposed v2 manifest value, not
/// a change to the store format. It is not yet published by the collector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Directory {
    bits: u8,
    root: Option<NodeRef>,
}

/// One radix node uses at most 128 children or leaf shard records.
#[derive(Clone, Copy)]
enum Entry {
    Child(NodeRef),
    Shard(Shard),
}

struct Node {
    bits: u8,
    consumed: u8,
    prefix: u64,
    entries: Vec<(u8, Entry)>,
}

fn stride(bits: u8, consumed: u8) -> u8 {
    (bits - consumed).min(STRIDE)
}

fn slot_of(shard: u64, bits: u8, consumed: u8) -> u8 {
    let width = stride(bits, consumed);
    ((shard >> (bits - consumed - width)) & ((1u64 << width) - 1)) as u8
}

fn valid_shard(shard: Shard) -> bool {
    // The canonical directory does not represent empty leaves; a filter
    // only accelerates a real run.
    shard.run.is_some()
}

impl Node {
    fn leaf(&self) -> bool {
        self.consumed + stride(self.bits, self.consumed) == self.bits
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.entries.len() * (1 + if self.leaf() { SHARD_BYTES } else { REF_BYTES }));
        out.extend_from_slice(MAGIC);
        out.push(self.bits);
        out.push(self.consumed);
        out.extend_from_slice(&self.prefix.to_be_bytes());
        out.extend_from_slice(&(self.entries.len() as u16).to_be_bytes());
        for (slot, entry) in &self.entries {
            out.push(*slot);
            match entry {
                Entry::Child(r) => r.encode(&mut out),
                Entry::Shard(s) => {
                    put_name(&mut out, s.run);
                    put_name(&mut out, s.filter);
                }
            }
        }
        out
    }

    fn parse(b: &[u8], bits: u8, consumed: u8, prefix: u64) -> Option<Self> {
        if b.len() < HEADER || b.len() > MAX_NODE || &b[..8] != MAGIC || b[8] != bits || b[9] != consumed
            || bits > MAX_BITS || consumed > bits || consumed % STRIDE != 0
            || prefix >= (1u64 << consumed)
            || u64::from_be_bytes(b[10..18].try_into().ok()?) != prefix
        {
            return None;
        }
        let count = u16::from_be_bytes(b[18..20].try_into().ok()?) as usize;
        let width = stride(bits, consumed);
        let leaf = consumed + width == bits;
        let record_bytes = 1 + if leaf { SHARD_BYTES } else { REF_BYTES };
        if count == 0 || count > (1usize << width) || b.len() != HEADER + count * record_bytes {
            return None;
        }
        let mut entries = Vec::with_capacity(count);
        let mut last = None;
        for r in b[HEADER..].chunks_exact(record_bytes) {
            let slot = r[0];
            if usize::from(slot) >= (1usize << width) || last.is_some_and(|p| p >= slot) {
                return None;
            }
            last = Some(slot);
            let entry = if leaf {
                let run = take_name(&r[1..1 + NAME_BYTES]).ok()?;
                let filter = take_name(&r[1 + NAME_BYTES..]).ok()?;
                let shard = Shard { run, filter };
                if !valid_shard(shard) {
                    return None;
                }
                Entry::Shard(shard)
            } else {
                Entry::Child(NodeRef::decode(&r[1..])?)
            };
            entries.push((slot, entry));
        }
        Some(Self { bits, consumed, prefix, entries })
    }
}

fn put_node(store: &Store, node: Node) -> Result<NodeRef> {
    let bytes = node.bytes();
    if bytes.len() > MAX_NODE {
        return Err(bad("index directory node is too large"));
    }
    let name = NodeRef { id: store.object_id(&bytes), len: bytes.len() as u32 };
    let key = name.key();
    match swap_sure(&*store.values, Space::Index, &key, None, &bytes) {
        Ok(_) => Ok(name),
        Err(e) if e.kind == ErrorKind::CasConflict => {
            // Reuse only immutable bytes with precisely the same content.
            if store.get(Space::Index, &key)?.is_some_and(|(old, _)| old == bytes) {
                Ok(name)
            } else {
                Err(corrupt("index directory content address already names different bytes"))
            }
        }
        Err(e) => Err(e.into()),
    }
}

fn read_node(store: &Store, name: NodeRef, bits: u8, consumed: u8, prefix: u64) -> Result<Node> {
    let Some((bytes, _)) = store.get(Space::Index, &name.key())? else {
        return Err(corrupt("index directory node is missing"));
    };
    if bytes.len() != name.len as usize || store.object_id(&bytes) != name.id {
        return Err(corrupt("index directory node hash or length"));
    }
    Node::parse(&bytes, bits, consumed, prefix).ok_or_else(|| corrupt("invalid index directory node"))
}

impl Directory {
    /// Number of high digest bits used to partition the shard space.
    pub fn bits(&self) -> u8 {
        self.bits
    }

    /// Canonical v2 manifest value. Older format-11 readers treat the
    /// version byte as unknown and fall back to the full refresh.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = vec![VERSION, self.bits, u8::from(self.root.is_some())];
        if let Some(root) = self.root {
            root.encode(&mut bytes);
        }
        bytes
    }

    /// Parse the root without reading any node, rejecting unsupported or
    /// malformed encodings. V1 remains the existing Manifest parser's job.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 3 || bytes[0] != VERSION || bytes[1] > MAX_BITS {
            return None;
        }
        let root = match bytes[2] {
            0 if bytes.len() == 3 => None,
            1 if bytes.len() == 3 + REF_BYTES => Some(NodeRef::decode(&bytes[3..])?),
            _ => return None,
        };
        Some(Self { bits: bytes[1], root })
    }

    /// Build a canonical sparse radix directory with O(depth * 128) builder
    /// memory, from strictly increasing nonempty shard records. The builder
    /// writes children before parents and reuses identical immutable nodes.
    /// It intentionally does not publish or remove any manifest key.
    pub fn build(store: &Store, bits: u8, entries: impl IntoIterator<Item = (u64, Shard)>) -> Result<Self> {
        if bits > MAX_BITS {
            return Err(bad("index directory shard bits are too many"));
        }
        let mut entries = entries.into_iter().peekable();
        let root = if entries.peek().is_some() {
            Some(build_node(store, bits, 0, 0, &mut entries)?)
        } else {
            None
        };
        if entries.peek().is_some() {
            return Err(bad("index directory has an out of range shard"));
        }
        Ok(Self { bits, root })
    }

    /// Look up a shard using at most one verified node per radix level.
    /// A missing/corrupt node is an error, never proof of an empty shard.
    pub fn lookup_shard(&self, store: &Store, shard: u64) -> Result<Option<Shard>> {
        if shard >= (1u64 << self.bits) {
            return Err(bad("index directory shard is out of range"));
        }
        let Some(mut name) = self.root else {
            return Ok(None);
        };
        let (mut consumed, mut prefix) = (0, 0);
        loop {
            let node = read_node(store, name, self.bits, consumed, prefix)?;
            let slot = slot_of(shard, self.bits, consumed);
            let Ok(i) = node.entries.binary_search_by_key(&slot, |(slot, _)| *slot) else {
                return Ok(None);
            };
            match node.entries[i].1 {
                Entry::Shard(s) => return Ok(Some(s)),
                Entry::Child(child) => {
                    let width = stride(self.bits, consumed);
                    consumed += width;
                    prefix = (prefix << width) | u64::from(slot);
                    name = child;
                }
            }
        }
    }

    /// Select the shard by high bits of the same tagged digest as v1.
    pub fn lookup(&self, store: &Store, id: &ObjectId) -> Result<Option<Shard>> {
        let digest = u64::from_be_bytes(id.0[1..9].try_into().unwrap());
        self.lookup_shard(store, if self.bits == 0 { 0 } else { digest >> (64 - self.bits) })
    }
}

fn build_node<I: Iterator<Item = (u64, Shard)>>(
    store: &Store, bits: u8, consumed: u8, prefix: u64,
    input: &mut std::iter::Peekable<I>,
) -> Result<NodeRef> {
    let width = stride(bits, consumed);
    let leaf = consumed + width == bits;
    let mut entries = Vec::new();
    let mut last = None;
    while let Some(&(shard, _)) = input.peek() {
        if shard >= (1u64 << bits) {
            return Err(bad("index directory shard is out of range"));
        }
        if shard >> (bits - consumed) != prefix {
            break;
        }
        let slot = slot_of(shard, bits, consumed);
        if last.is_some_and(|p| p >= slot) {
            return Err(bad("index directory shards must be strictly increasing"));
        }
        last = Some(slot);
        let entry = if leaf {
            let (_, shard) = input.next().unwrap();
            if !valid_shard(shard) {
                return Err(bad("index directory entry has no run"));
            }
            Entry::Shard(shard)
        } else {
            Entry::Child(build_node(store, bits, consumed + width, (prefix << width) | u64::from(slot), input)?)
        };
        entries.push((slot, entry));
    }
    if entries.is_empty() {
        return Err(bad("empty index directory node"));
    }
    put_node(store, Node { bits, consumed, prefix, entries })
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::{PackKey, SnapName, mem_shared::MemShared};
    use std::sync::Arc;

    fn store() -> (Store, tempfile::TempDir) {
        let mem = Arc::new(MemShared::new());
        let scratch = tempfile::tempdir().unwrap();
        (Store::new(mem.clone(), mem, scratch.path().to_path_buf()), scratch)
    }

    fn shard(s: &Store, n: u64) -> Shard {
        Shard { run: Some(SnapName { key: PackKey(s.object_id(&n.to_be_bytes()).0), len: n + 1024 }), filter: None }
    }

    #[test]
    fn sparse_32_bit_directory_is_canonical_and_does_not_flatten() {
        let (s, _scratch) = store();
        let records = [(0, shard(&s, 1)), (17, shard(&s, 2)), (1 << 31, shard(&s, 3)), (u32::MAX as u64, shard(&s, 4))];
        let first = Directory::build(&s, 32, records).unwrap();
        assert_eq!(first, Directory::build(&s, 32, records).unwrap());
        assert_eq!(Directory::from_bytes(&first.to_bytes()), Some(first));
        assert!(super::super::Manifest::is_unknown_version(&first.to_bytes()));
        for (num, record) in records {
            assert_eq!(first.lookup_shard(&s, num).unwrap(), Some(record));
        }
        assert_eq!(first.lookup_shard(&s, 18).unwrap(), None);
        assert!(first.lookup_shard(&s, 1 << 32).is_err());
        let nodes = s.values.list(Space::Index, NODE_PREFIX, None, 100).unwrap();
        assert!(nodes.len() <= 20 && nodes.len() > 4, "node count is sparse: {}", nodes.len());
        let changed = Directory::build(&s, 32, [(0, shard(&s, 8)), records[1], records[2], records[3]]).unwrap();
        assert_ne!(first, changed);
        let a = read_node(&s, first.root.unwrap(), 32, 0, 0).unwrap();
        let b = read_node(&s, changed.root.unwrap(), 32, 0, 0).unwrap();
        // Changing one leaf does not change the unrelated upper-half subtree.
        let a_ref = a.entries.iter().find(|(slot, _)| *slot == 64).unwrap();
        let b_ref = b.entries.iter().find(|(slot, _)| *slot == 64).unwrap();
        assert!(matches!((&a_ref.1, &b_ref.1), (Entry::Child(x), Entry::Child(y)) if x == y));
        assert_eq!(first.lookup_shard(&s, 0).unwrap(), Some(records[0].1));
    }

    #[test]
    fn missing_or_corrupt_child_is_not_an_empty_shard() {
        let (s, _scratch) = store();
        let d = Directory::build(&s, 16, [(9, shard(&s, 3))]).unwrap();
        let root = read_node(&s, d.root.unwrap(), 16, 0, 0).unwrap();
        let Entry::Child(child) = root.entries[0].1 else { panic!("expected child") };
        s.values.remove(Space::Index, &child.key()).unwrap();
        assert!(d.lookup_shard(&s, 9).is_err());
        assert_eq!(d.lookup_shard(&s, 1 << 15).unwrap(), None);
        let d = Directory::build(&s, 16, [(9, shard(&s, 3))]).unwrap();
        let (mut bytes, version) = s.get(Space::Index, &child.key()).unwrap().unwrap();
        bytes[0] ^= 1;
        swap_sure(&*s.values, Space::Index, &child.key(), Some(&version), &bytes).unwrap();
        assert!(d.lookup_shard(&s, 9).is_err());
    }

    #[test]
    fn malformed_root_and_unsorted_or_empty_shards_are_rejected() {
        let (s, _scratch) = store();
        let a = shard(&s, 1);
        assert!(Directory::build(&s, 16, [(3, a), (2, a)]).is_err());
        assert!(Directory::build(&s, 2, [(4, a)]).is_err());
        assert!(Directory::build(&s, 0, [(0, Shard::default())]).is_err());
        assert!(Directory::build(&s, MAX_BITS + 1, []).is_err());
        assert!(Directory::from_bytes(&[VERSION, 33, 0]).is_none());
        assert!(Directory::from_bytes(&[VERSION, 0, 1]).is_none());
        let empty = Directory::build(&s, 0, []).unwrap();
        assert_eq!(empty.lookup_shard(&s, 0).unwrap(), None);
        let one = Directory::build(&s, 0, [(0, a)]).unwrap();
        assert_eq!(one.lookup_shard(&s, 0).unwrap(), Some(a));
    }
}
