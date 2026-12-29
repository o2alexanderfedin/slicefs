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
//! - Kind confusion. The collector parses one object under every kind that
//!   reaches it, and the same bytes can come under two kinds (the empty leaf
//!   of a prolly map has one id in all four maps). So the leaf of each map has a
//!   shape that no other map has, or it gives no links: the manifest leaf is a
//!   key of 8 bytes and a value of 33 bytes (a manifest page), the xattr leaf is a key of at least
//!   9 bytes and a value that decodes as an xattr value, and the inode and
//!   dir leaves give no links and are not parsed beyond the node.

use crate::kinds::*;
use crate::manifest_pages;
use crate::store::root_rec;
use crate::xattr::spilled_link;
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

/// Validate a leaf entry for the map kind and give its link, if any. This
/// is deliberately shared by validation and replay: do not emit a reference
/// before the entire node (including its kind-specific entries) checks.
fn leaf_link(kind: u8, k: &[u8], v: &[u8]) -> Result<Option<(ObjectId, u8)>> {
    match kind {
        K_MAP_MANIFEST => {
            // A failed NodeWriter put leaves ZERO. It has no link to follow
            // or pin; the commit will report the original put error.
            if v.len() == KEY_BYTES && v.iter().all(|b| *b == 0) {
                return Ok(None);
            }
            let key: [u8; KEY_BYTES] = v
                .try_into()
                .ok()
                .filter(|_| k.len() == 8)
                .ok_or_else(|| corrupt(format!("a leaf of kind {kind} with a key of {} bytes and a value of {} bytes", k.len(), v.len())))?;
            Ok(Some((ObjectId(key), K_MANIFEST_PAGE)))
        }
        K_MAP_XATTR => {
            if k.len() < XATTR_KEY_MIN {
                return Err(corrupt(format!("a leaf of kind {kind} with a key of {} bytes", k.len())));
            }
            Ok(spilled_link(v).map_err(|e| corrupt(format!("a leaf of kind {kind}: {e}")))?
                .map(|key| (ObjectId(key.0), K_SFM)))
        }
        // The inode and dir leaves hold no key that is kept alive.
        _ => Ok(None),
    }
}

fn visit_node_refs(kind: u8, data: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> Result<()>) -> Result<()> {
    let node = prolly::parse_view(data).map_err(|e| corrupt(format!("an object of kind {kind}: {e}")))?;
    if node.level() == 0 {
        if kind != K_MAP_MANIFEST && kind != K_MAP_XATTR {
            return Ok(());
        }
        // A malformed later entry must not leave an earlier link pinned.
        for e in node.entries() {
            let prolly::EntryRef::Leaf { key, value } = e else { unreachable!("leaf node") };
            leaf_link(kind, key, value)?;
        }
        for e in node.entries() {
            let prolly::EntryRef::Leaf { key, value } = e else { unreachable!("leaf node") };
            if let Some((id, k)) = leaf_link(kind, key, value)? {
                visit(id, k)?;
            }
        }
    } else {
        for e in node.entries() {
            let prolly::EntryRef::Internal { id, .. } = e else { unreachable!("internal node") };
            visit(id, kind)?;
        }
    }
    Ok(())
}

/// Four map roots, each with the kind of its map. Validate length before
/// emitting any links.
fn visit_root_refs(data: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> Result<()>) -> Result<()> {
    if data.len() != root_rec::SIZE {
        return Err(corrupt(format!("a root record of {} bytes, not {}", data.len(), root_rec::SIZE)));
    }
    for (o, kind) in [
        (root_rec::INODE_DATA, K_MAP_INODE),
        (root_rec::DIR_DATA, K_MAP_DIR),
        (root_rec::MANIFEST_DATA, K_MAP_MANIFEST),
        (root_rec::XATTR_DATA, K_MAP_XATTR),
    ] {
        let key: [u8; KEY_BYTES] = data[o..o + KEY_BYTES].try_into().expect("a field of the record");
        visit(ObjectId(key), kind)?;
    }
    Ok(())
}

/// The tree and optional view of the commit are strong links. Its parents
/// are weak links: a long history does not keep every old tree.
fn visit_commit_refs(data: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> Result<()>) -> Result<()> {
    let c = crate::commit::Commit::decode_borrowed(data).map_err(|e| corrupt(format!("a commit: {e}")))?;
    visit(ObjectId(c.tree.0), K_ROOT)?;
    if let Some(v) = c.view {
        visit(ObjectId(v.root.0), K_SFM)?;
    }
    Ok(())
}

/// Manifest pages: content keys at level 0, pages of the level below
/// above it. ZERO names no object.
fn visit_page_refs(data: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> Result<()>) -> Result<()> {
    let (level, body) = manifest_pages::decode(data).map_err(|e| corrupt(format!("a manifest page: {e}")))?;
    let kind = if level == 0 { K_SFM } else { K_MANIFEST_PAGE };
    for k in manifest_pages::keys_of(body).filter(|k| *k != slicefs_traits::key::ObjectKey::ZERO) {
        visit(ObjectId(k.0), kind)?;
    }
    Ok(())
}

impl storage_engine::Refs for SliceRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> Result<Vec<(ObjectId, u8)>> {
        // Compatibility path for callers that need an owned vector.
        // SFM nodes know their exact reference count.
        if kind == K_SFM {
            return chunk_store::file::sfm_refs(data);
        }
        let mut links = Vec::new();
        self.visit_refs(kind, data, &mut |id, k| {
            links.push((id, k));
            Ok(())
        })?;
        Ok(links)
    }

    fn visit_refs(&self, kind: u8, data: &[u8], visit: &mut dyn FnMut(ObjectId, u8) -> Result<()>) -> Result<()> {
        match kind {
            K_CHUNK | K_FORMAT => Ok(()),
            K_SFM => chunk_store::file::visit_sfm_refs(data, visit),
            K_MAP_MANIFEST | K_MAP_XATTR | K_MAP_INODE | K_MAP_DIR => visit_node_refs(kind, data, visit),
            K_ROOT => visit_root_refs(data, visit),
            K_COMMIT => visit_commit_refs(data, visit),
            K_MANIFEST_PAGE => visit_page_refs(data, visit),
            K_HEAD => Err(corrupt("kind 11 is retired".into())),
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
