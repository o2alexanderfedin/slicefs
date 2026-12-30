//! Experimental content-addressed shard directory for #714/#715.
//! This module is available only with index-internals. It does not publish
//! a store manifest, change GC, or replace the format-11 reader.
use super::{NAME_BYTES, Shard, put_name, take_name};
use crate::error::{Result, bad, corrupt};
use object_core::ObjectId;
use object_core::hash::ObjectHasher;

const FANOUT_BITS: u8 = 7;
const FANOUT: usize = 1 << FANOUT_BITS;
const VERSION: u8 = 1;
const HEADER: usize = 4;
const LEAF_ENTRY: usize = 1 + 2 * NAME_BYTES;
const BRANCH_ENTRY: usize = 1 + 33 + 2;
const MAX_NODE: usize = HEADER + FANOUT * LEAF_ENTRY;

/// Immutable node address and the expected length of its encoded bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeRef {
    pub key: ObjectId,
    pub len: u16,
}

/// Test/benchmark storage for immutable nodes. An implementation must never
/// replace a key with other bytes; putting the same node twice is a no-op.
pub trait Nodes {
    fn get(&self, key: &ObjectId) -> Result<Option<Vec<u8>>>;
    fn put(&mut self, key: ObjectId, bytes: Vec<u8>) -> Result<()>;
}

/// An unpublished experimental root. The production manifest will eventually
/// name this root; the root's bits and hash algorithm come from that manifest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Root {
    pub bits: u8,
    pub node: Option<NodeRef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Leaf(Shard),
    Branch(NodeRef),
}

type Node = Vec<(u8, Entry)>;

fn levels(bits: u8) -> u8 {
    bits.div_ceil(FANOUT_BITS).max(1)
}

fn limit(bits: u8) -> u64 {
    1u64 << bits
}

fn slot(shard: u32, level: u8) -> u8 {
    ((shard >> (FANOUT_BITS * (level - 1))) & (FANOUT as u32 - 1)) as u8
}

fn encode(level: u8, entries: &Node) -> Vec<u8> {
    let size = if level == 1 { LEAF_ENTRY } else { BRANCH_ENTRY };
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * size);
    bytes.extend([VERSION, level]);
    bytes.extend((entries.len() as u16).to_le_bytes());
    for (slot, entry) in entries {
        bytes.push(*slot);
        match entry {
            Entry::Leaf(shard) => {
                put_name(&mut bytes, shard.run);
                put_name(&mut bytes, shard.filter);
            }
            Entry::Branch(child) => {
                bytes.extend(child.key.0);
                bytes.extend(child.len.to_le_bytes());
            }
        }
    }
    bytes
}

fn decode(bytes: &[u8], level: u8) -> Result<Node> {
    let invalid = || corrupt("invalid radix manifest node");
    if bytes.len() < HEADER || bytes[0] != VERSION || bytes[1] != level || level == 0 || level > levels(32) {
        return Err(invalid());
    }
    let count = u16::from_le_bytes([bytes[2], bytes[3]]) as usize;
    let width = if level == 1 { LEAF_ENTRY } else { BRANCH_ENTRY };
    if count == 0 || count > FANOUT || bytes.len() != HEADER + count * width {
        return Err(invalid());
    }
    let mut entries: Node = Vec::with_capacity(count);
    for record in bytes[HEADER..].chunks_exact(width) {
        let slot = record[0];
        if slot as usize >= FANOUT || entries.last().is_some_and(|(previous, _)| *previous >= slot) {
            return Err(invalid());
        }
        let entry = if level == 1 {
            let run = take_name(&record[1..1 + NAME_BYTES]).map_err(|_| invalid())?;
            let filter = take_name(&record[1 + NAME_BYTES..]).map_err(|_| invalid())?;
            let shard = Shard { run, filter };
            if shard == Shard::default() {
                return Err(invalid());
            }
            Entry::Leaf(shard)
        } else {
            let key = ObjectId(record[1..34].try_into().expect("33 bytes"));
            let len = u16::from_le_bytes([record[34], record[35]]);
            if len as usize <= HEADER || len as usize > MAX_NODE {
                return Err(invalid());
            }
            Entry::Branch(NodeRef { key, len })
        };
        entries.push((slot, entry));
    }
    Ok(entries)
}

fn read(nodes: &impl Nodes, hasher: &dyn ObjectHasher, node: NodeRef, level: u8) -> Result<Node> {
    if node.len as usize <= HEADER || node.len as usize > MAX_NODE {
        return Err(corrupt("invalid radix manifest node length"));
    }
    let bytes = nodes.get(&node.key)?.ok_or_else(|| corrupt("missing radix manifest node"))?;
    if bytes.len() != node.len as usize || hasher.id(&bytes) != node.key {
        return Err(corrupt("radix manifest node does not match its key"));
    }
    decode(&bytes, level)
}

fn write(nodes: &mut impl Nodes, hasher: &dyn ObjectHasher, level: u8, entries: &Node) -> Result<Option<NodeRef>> {
    if entries.is_empty() {
        return Ok(None);
    }
    let bytes = encode(level, entries);
    let name = NodeRef { key: hasher.id(&bytes), len: bytes.len() as u16 };
    nodes.put(name.key, bytes)?;
    Ok(Some(name))
}

impl Root {
    /// An empty directory of up to 2^32 uniformly distributed shards.
    pub fn empty(bits: u8) -> Result<Self> {
        if bits > 32 {
            return Err(bad("too many radix manifest shard bits"));
        }
        Ok(Self { bits, node: None })
    }

    /// The root and only the nodes on the requested shard's path are read.
    pub fn lookup(&self, nodes: &impl Nodes, hasher: &dyn ObjectHasher, shard: u32) -> Result<Shard> {
        self.check_shard(shard)?;
        let mut node = self.node;
        for level in (1..=levels(self.bits)).rev() {
            let Some(name) = node else { return Ok(Shard::default()) };
            let entries = read(nodes, hasher, name, level)?;
            let s = slot(shard, level);
            let Ok(i) = entries.binary_search_by_key(&s, |e| e.0) else {
                return Ok(Shard::default());
            };
            match entries[i].1 {
                Entry::Leaf(value) => return Ok(value),
                Entry::Branch(child) => node = Some(child),
            }
        }
        Err(corrupt("radix manifest missing leaf"))
    }

    fn check_shard(&self, shard: u32) -> Result<()> {
        if self.bits > 32 || u64::from(shard) >= limit(self.bits) {
            return Err(bad("shard outside radix manifest"));
        }
        Ok(())
    }

    /// Apply one caller-bounded sorted batch. An empty shard removes it.
    /// Each affected node is visited and written at most once per batch;
    /// unchanged children retain exactly their previous content addresses.
    /// This only produces the new root, not a publication or deletion.
    pub fn update(&self, nodes: &mut impl Nodes, hasher: &dyn ObjectHasher, changes: &[(u32, Shard)]) -> Result<Self> {
        if self.bits > 32 || changes.windows(2).any(|w| w[0].0 >= w[1].0) {
            return Err(bad("radix manifest changes must be strictly sorted"));
        }
        if let Some((last, _)) = changes.last() {
            self.check_shard(*last)?;
        }
        let node = rewrite(nodes, hasher, self.node, levels(self.bits), changes)?;
        Ok(Self { bits: self.bits, node })
    }
}

fn rewrite(nodes: &mut impl Nodes, hasher: &dyn ObjectHasher, old: Option<NodeRef>, level: u8, changes: &[(u32, Shard)]) -> Result<Option<NodeRef>> {
    if changes.is_empty() {
        return Ok(old);
    }
    let mut entries = match old {
        Some(name) => read(nodes, hasher, name, level)?,
        None => Vec::new(),
    };
    let mut changed = false;
    let mut from = 0;
    while from < changes.len() {
        let s = slot(changes[from].0, level);
        let end = from + changes[from..].partition_point(|(shard, _)| slot(*shard, level) == s);
        let position = entries.binary_search_by_key(&s, |e| e.0);
        let previous = position.ok().map(|i| entries[i].1);
        let replacement = if level == 1 {
            if end != from + 1 {
                return Err(bad("multiple changes of one radix manifest shard"));
            }
            let value = changes[from].1;
            (value != Shard::default()).then_some(Entry::Leaf(value))
        } else {
            let child = match previous {
                Some(Entry::Branch(name)) => Some(name),
                None => None,
                _ => return Err(corrupt("radix manifest branch expected")),
            };
            rewrite(nodes, hasher, child, level - 1, &changes[from..end])?.map(Entry::Branch)
        };
        if previous != replacement {
            changed = true;
            match (position, replacement) {
                (Ok(i), Some(entry)) => entries[i].1 = entry,
                (Ok(i), None) => { entries.remove(i); }
                (Err(i), Some(entry)) => entries.insert(i, (s, entry)),
                (Err(_), None) => {}
            }
        }
        from = end;
    }
    if changed { write(nodes, hasher, level, &entries) } else { Ok(old) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_core::hash::DEFAULT_HASHER;
    use std::collections::HashMap;
    use std::cell::Cell;
    use storage::{PackKey, SnapName};

    #[derive(Default)]
    struct Memory {
        nodes: HashMap<ObjectId, Vec<u8>>,
        reads: Cell<usize>,
        writes: usize,
    }

    impl Nodes for Memory {
        fn get(&self, key: &ObjectId) -> Result<Option<Vec<u8>>> {
            self.reads.set(self.reads.get() + 1);
            Ok(self.nodes.get(key).cloned())
        }

        fn put(&mut self, key: ObjectId, bytes: Vec<u8>) -> Result<()> {
            self.writes += 1;
            if let Some(old) = self.nodes.insert(key, bytes.clone()) {
                assert_eq!(old, bytes);
            }
            Ok(())
        }
    }

    fn shard(n: u32) -> Shard {
        Shard { run: Some(SnapName { key: PackKey(DEFAULT_HASHER.id(&n.to_le_bytes()).0), len: 100 }), filter: None }
    }

    #[test]
    fn dense_v1_sized_directory_and_batched_updates_share_paths() {
        let mut nodes = Memory::default();
        let all: Vec<_> = (0..65536).map(|n| (n, shard(n))).collect();
        let root = Root::empty(16).unwrap().update(&mut nodes, DEFAULT_HASHER, &all).unwrap();
        assert_eq!(nodes.nodes.len(), 517);
        assert!(root.node.unwrap().len < 4096);
        for n in [0, 127, 128, 32767, 32768, 65535] {
            assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, n).unwrap(), shard(n));
        }
        nodes.reads.set(0);
        assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, 10).unwrap(), shard(10));
        assert_eq!(nodes.reads.get(), 3);
        let old_writes = nodes.writes;
        let next = root.update(&mut nodes, DEFAULT_HASHER, &[(10, shard(100000)), (11, shard(100001))]).unwrap();
        assert_eq!(nodes.writes - old_writes, 3, "one rewritten path, shared by both changes");
        assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, 10).unwrap(), shard(10), "old immutable root still works");
        assert_eq!(next.lookup(&nodes, DEFAULT_HASHER, 10).unwrap(), shard(100000));
        assert_eq!(next.lookup(&nodes, DEFAULT_HASHER, 65535).unwrap(), shard(65535));
        let before = nodes.writes;
        assert_eq!(next.update(&mut nodes, DEFAULT_HASHER, &[(10, shard(100000))]).unwrap(), next);
        assert_eq!(nodes.writes, before, "no-op writes no nodes");
    }

    #[test]
    fn sparse_32_bit_directory_and_removal() {
        let mut nodes = Memory::default();
        let root = Root::empty(32).unwrap().update(&mut nodes, DEFAULT_HASHER, &[(0, shard(1)), (u32::MAX, shard(2))]).unwrap();
        assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, u32::MAX).unwrap(), shard(2));
        assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, 1).unwrap(), Shard::default());
        let next = root.update(&mut nodes, DEFAULT_HASHER, &[(0, Shard::default()), (u32::MAX, Shard::default())]).unwrap();
        assert_eq!(next.node, None);
        assert_eq!(root.lookup(&nodes, DEFAULT_HASHER, 0).unwrap(), shard(1));
        assert!(Root::empty(16).unwrap().update(&mut nodes, DEFAULT_HASHER, &[(65536, shard(1))]).is_err());
        assert!(root.update(&mut nodes, DEFAULT_HASHER, &[(2, shard(1)), (2, shard(2))]).is_err());
    }

    #[test]
    fn wrong_node_bytes_do_not_give_another_shard() {
        let mut nodes = Memory::default();
        let root = Root::empty(0).unwrap().update(&mut nodes, DEFAULT_HASHER, &[(0, shard(1))]).unwrap();
        let key = root.node.unwrap().key;
        nodes.nodes.get_mut(&key).unwrap()[HEADER + 2] ^= 1;
        assert!(root.lookup(&nodes, DEFAULT_HASHER, 0).is_err());
    }
}
