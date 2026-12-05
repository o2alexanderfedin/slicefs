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
//! - A kind that no plan writes yet (the commit, the root record, a page of the
//!   manifest list, the head record) is `Corrupt` ("not written yet"). The
//!   collector is off until plan 41-21, and those kinds are written by plans
//!   41-15 and 41-17.
//! - Kind confusion. The collector parses one object under every kind that
//!   reaches it, and the same bytes can come under two kinds (the empty leaf
//!   of a prolly map has one id in all five maps). So the leaf of each map has a
//!   shape that no other map has, or it gives no links: the manifest leaf is a
//!   key of 8 bytes and a value of 33 bytes, the xattr leaf is a key of at least
//!   9 bytes and a value that decodes as an xattr value, and the refcount,
//!   inode and dir leaves give no links and are not parsed beyond the node.

use crate::kinds::*;
use crate::pmap::TreeValue;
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
                out.push((ObjectId(key), K_SFM));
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

impl storage_engine::Refs for SliceRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
        match kind {
            K_CHUNK | K_FORMAT => Ok(Vec::new()),
            K_SFM => chunk_store::file::sfm_refs(data),
            K_MAP_MANIFEST | K_MAP_REFCOUNT | K_MAP_XATTR | K_MAP_INODE | K_MAP_DIR => node_refs(kind, data),
            K_COMMIT | K_ROOT | K_MANIFEST_PAGE | K_HEAD => Err(corrupt(format!("kind {kind} is not written yet"))),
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
