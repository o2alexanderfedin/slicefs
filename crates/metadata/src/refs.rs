//! `SliceRefs`: the links of a SliceFS object, from its kind and its bytes.
//!
//! One object of this type is given to the front (`chunk_store::Options::refs`)
//! and to the collector (`storage_engine::collect`), so the writer of a node
//! and the collector cannot disagree about its links. The table of kinds and
//! links, and the reason that each number is fixed, is in [`crate::kinds`].
//!
//! # Rules
//!
//! - Total. The bytes can come from a shared store that another machine
//!   wrote. For any bytes and any kind the result is `Ok` or
//!   `Err(Corrupt)`, never a panic, and no allocation is sized by a number in
//!   the bytes that the length of the bytes does not hold.
//! - An unknown kind is `Corrupt`. Not knowing a kind is no reason to delete
//!   what it links to, and a collector that stops is safe.
//! - A kind that no plan writes yet (the head record) is `Corrupt` ("not
//!   written yet"). The collector is off until plan 41-21, and that kind is
//!   written by plan 41-17.
//! - Kind confusion. The collector parses one object under every kind that
//!   reaches it, and the same bytes can come under two kinds (the empty leaf
//!   of a prolly map has one id in all five maps). So the leaf of each map has a
//!   shape that no other map has, or it gives no links: the manifest leaf is a
//!   key of 8 bytes and a value of 33 bytes (a manifest page), the xattr leaf is a key of at least
//!   9 bytes and a value that decodes as an xattr value, and the refcount,
//!   inode and dir leaves give no links and are not parsed beyond the node.

use crate::kinds::*;
use crate::manifest_pages;
use crate::pmap::TreeValue;
use crate::store::root_rec;
use crate::xattr::XattrValue;
use chunk_store::ObjectId;
use slicefs_traits::key::KEY_BYTES;
use storage_engine::{Error, Result};

/// The shortest key of an xattr leaf: the 8 bytes of the inode, and a name.
const XATTR_KEY_MIN: usize = 9;

/// The links of SliceFS objects.
#[derive(Clone, Copy, Debug, Default)]
pub struct SliceRefs;

fn corrupt(what: String) -> Error {
    Error::Corrupt(what)
}

/// A prolly node of the map of `kind`.
fn node_refs(kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
    match prolly::parse(data).map_err(|e| corrupt(format!("an object of kind {kind}: {e}")))? {
        prolly::Parsed::Internal { children, .. } => Ok(children.into_iter().map(|id| (id, kind)).collect()),
        prolly::Parsed::Leaf(entries) => leaf_refs(kind, &entries),
    }
}

fn leaf_refs(kind: u8, entries: &[(Vec<u8>, Vec<u8>)]) -> Result<Vec<(ObjectId, u8)>> {
    let mut out = Vec::new();
    match kind {
        K_MAP_MANIFEST => {
            for (k, v) in entries {
                // The key of a put that failed: `NodeWriter::put_node` gives
                // `ObjectKey::ZERO` and keeps the error, and the next commit
                // returns that error. ZERO names no object (no hash has tag
                // 0), so it has no link to follow or to pin. The commit then
                // fails with the put error, not with a pin error that hides it.
                if v.iter().all(|b| *b == 0) && v.len() == KEY_BYTES {
                    continue;
                }
                let key: [u8; KEY_BYTES] = v
                    .as_slice()
                    .try_into()
                    .ok()
                    .filter(|_| k.len() == 8)
                    .ok_or_else(|| corrupt(format!("a leaf of kind {kind} with a key of {} bytes and a value of {} bytes", k.len(), v.len())))?;
                out.push((ObjectId(key), K_MANIFEST_PAGE));
            }
        }
        K_MAP_XATTR => {
            for (k, v) in entries {
                if k.len() < XATTR_KEY_MIN {
                    return Err(corrupt(format!("a leaf of kind {kind} with a key of {} bytes", k.len())));
                }
                match XattrValue::decode(v).map_err(|e| corrupt(format!("a leaf of kind {kind}: {e}")))? {
                    XattrValue::Spilled(key) => out.push((ObjectId(key.0), K_SFM)),
                    XattrValue::Inline(_) => {}
                }
            }
        }
        // The refcount, inode and dir leaves hold no key that is kept alive.
        _ => {}
    }
    Ok(out)
}

/// The five map roots of a root record, each with the kind of its map.
fn root_refs(data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
    if data.len() != root_rec::SIZE {
        return Err(corrupt(format!("a root record of {} bytes, not {}", data.len(), root_rec::SIZE)));
    }
    let at = |o: usize, kind: u8| {
        let key: [u8; KEY_BYTES] = data[o..o + KEY_BYTES].try_into().expect("a field of the record");
        (ObjectId(key), kind)
    };
    Ok(vec![
        at(root_rec::INODE_DATA, K_MAP_INODE),
        at(root_rec::DIR_DATA, K_MAP_DIR),
        at(root_rec::MANIFEST_DATA, K_MAP_MANIFEST),
        at(root_rec::XATTR_DATA, K_MAP_XATTR),
        at(root_rec::REFCOUNTS, K_MAP_REFCOUNT),
    ])
}

/// The tree of a commit. The parents are weak links: they are not returned,
/// so a long history does not keep every old tree.
fn commit_refs(data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
    let c = crate::commit::Commit::decode(data).map_err(|e| corrupt(format!("a commit: {e}")))?;
    Ok(vec![(ObjectId(c.tree.0), K_ROOT)])
}

/// The keys of a page of a manifest list: content keys (SFM1 roots) at level
/// 0, pages of the level below above it. ZERO is the key of a put that
/// failed (see the manifest leaf): it names no object and has no link.
fn page_refs(data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
    let (level, body) = manifest_pages::decode(data).map_err(|e| corrupt(format!("a manifest page: {e}")))?;
    let kind = if level == 0 { K_SFM } else { K_MANIFEST_PAGE };
    Ok(manifest_pages::keys_of(body).filter(|k| *k != slicefs_traits::key::ObjectKey::ZERO).map(|k| (ObjectId(k.0), kind)).collect())
}

impl storage_engine::Refs for SliceRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
        match kind {
            K_CHUNK | K_FORMAT => Ok(Vec::new()),
            K_SFM => chunk_store::file::sfm_refs(data),
            K_MAP_MANIFEST | K_MAP_REFCOUNT | K_MAP_XATTR | K_MAP_INODE | K_MAP_DIR => node_refs(kind, data),
            K_ROOT => root_refs(data),
            K_COMMIT => commit_refs(data),
            K_MANIFEST_PAGE => page_refs(data),
            K_HEAD => Err(corrupt(format!("kind {kind} is not written yet"))),
            _ => Err(corrupt(format!("unknown kind {kind}"))),
        }
    }
}

/// The options of a front that writes SliceFS objects: the defaults of
/// `chunk_store::Options`, with `SliceRefs` as the `Refs` of the front. A
/// caller that sets the hash, the profile or the zstd level takes these and
/// changes those fields.
pub fn options() -> chunk_store::Options {
    chunk_store::Options { refs: Some(std::sync::Arc::new(SliceRefs)), ..chunk_store::Options::default() }
}
