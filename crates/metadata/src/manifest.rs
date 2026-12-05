//! File manifest storage for SliceFS.
//!
//! A manifest here is the list of `ObjectKey`s that the metadata keeps for an
//! inode (`set_manifest` / `get_manifest`). It is stored as a paged tree of
//! `K_MANIFEST_PAGE` objects (`manifest_pages`): the engine reads the links
//! of each page from its bytes, and a long list does not grow RAM.
//!
//! This is not the manifest of the file content: the content of a file is a
//! tree of content-defined manifest nodes in the chunk store
//! (`chunk_store::file`, cut by `is_cut`), and a file's metadata keeps only
//! the key of that tree's root.

use slicefs_traits::key::ObjectKey;
use slicefs_traits::metadata::MetaError;

use crate::manifest_pages::{for_each_page_key, write_pages};

/// Store an ordered list of keys as pages (`NodeWrite`).
///
/// Returns the `ObjectKey` key of the root page, that can later be passed to
/// `load_manifest`. An empty block list is valid: it is one page with no key.
/// Each key must name an object in the store (the engine pins it).
pub fn intern_manifest(storage: &mut impl crate::store_io::NodeWrite, blocks: &[ObjectKey]) -> ObjectKey {
    storage.put_with(&mut |cs| write_pages(cs, blocks))
}

/// Read a manifest list (`NodeRead`).
///
/// Returns `MetaError::Corrupted` if the object is not a page of a manifest
/// list, or a page is damaged or in the wrong level. This puts the whole list
/// in RAM: it is for small lists and tests; the product code walks it with
/// `manifest_pages::for_each_page_key`.
pub fn load_manifest(io: &mut impl crate::store_io::NodeRead, key: &ObjectKey) -> Result<Vec<ObjectKey>, MetaError> {
    let mut blocks = Vec::new();
    for_each_page_key(io.chunk_store(), key, &mut |k| {
        blocks.push(k);
        Ok(())
    })?;
    Ok(blocks)
}

// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store_io::StoreIo;
    use slicefs_traits::key::KEY_BYTES;
    use tempfile::TempDir;

    fn make_io() -> (TempDir, StoreIo) {
        let dir = TempDir::new().unwrap();
        let io = StoreIo::open(dir.path()).unwrap();
        (dir, io)
    }

    /// A content key of the store: the root of a small value (the engine pins
    /// each link of a page, so a made-up key is a put error).
    fn content(io: &StoreIo, n: u32) -> ObjectKey {
        crate::store_io::put_value(io.store(), &n.to_le_bytes()).unwrap()
    }

    /// An object that is not a page, a page whose count does not fit its
    /// length, and a key with no object are errors, not a list.
    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_a_bad_or_missing_manifest_is_an_error() {
        use crate::store_io::NodeWrite;
        let (_dir, mut io) = make_io();
        let value = io.put_node(&[7u8; KEY_BYTES + 1]);
        assert!(matches!(load_manifest(&mut io, &value), Err(MetaError::Corrupted(_))));
        // A page that says 2 keys and has 1 and a half.
        let mut page = vec![0u8];
        page.extend_from_slice(&2u32.to_le_bytes());
        page.extend_from_slice(&[7u8; KEY_BYTES + KEY_BYTES / 2]);
        let odd = io.put_kind(crate::kinds::K_MANIFEST_PAGE, &page);
        assert_eq!(odd, ObjectKey::ZERO, "the put of a page that does not parse is refused");
        assert!(io.sync_written().is_err());
        let missing = ObjectKey::new(0x1e, [9; 32]);
        assert!(load_manifest(&mut io, &missing).is_err());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_empty_manifest_round_trip() {
        let (_dir, mut io) = make_io();
        let key = {
            let mut fsa = &mut io;
            intern_manifest(&mut fsa, &[])
        };
        let blocks = load_manifest(&mut io, &key).unwrap();
        assert!(blocks.is_empty());
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_single_block_round_trip() {
        let (_dir, mut io) = make_io();
        let block = content(&io, 1);
        let key = {
            let mut fsa = &mut io;
            intern_manifest(&mut fsa, &[block])
        };
        let blocks = load_manifest(&mut io, &key).unwrap();
        assert_eq!(blocks, vec![block]);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_multiple_blocks_round_trip() {
        let (_dir, mut io) = make_io();
        let b1 = content(&io, 0x01);
        let b2 = content(&io, 0x02);
        let b3 = content(&io, 0x03);
        let b4 = content(&io, 0xAB);
        let blocks = vec![b1, b2, b3, b4];
        let key = {
            let mut fsa = &mut io;
            intern_manifest(&mut fsa, &blocks)
        };
        let recovered = load_manifest(&mut io, &key).unwrap();
        assert_eq!(recovered, blocks);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_ordering_preserved() {
        let (_dir, mut io) = make_io();
        let blocks: Vec<ObjectKey> = (0..10).map(|i| content(&io, i)).collect();
        let key = {
            let mut fsa = &mut io;
            intern_manifest(&mut fsa, &blocks)
        };
        let recovered = load_manifest(&mut io, &key).unwrap();
        assert_eq!(recovered, blocks);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_two_different_manifests_produce_different_keys() {
        let (_dir, mut io) = make_io();
        let (c1, c2) = (content(&io, 1), content(&io, 2));
        let (k1, k2) = {
            let mut fsa = &mut io;
            let k1 = intern_manifest(&mut fsa, &[c1]);
            let k2 = intern_manifest(&mut fsa, &[c2]);
            (k1, k2)
        };
        assert_ne!(k1, k2);
    }

    #[test]
    #[cfg_attr(miri, ignore = "Miri does not support the punch-hole probe of FileIo (fallocate, fcntl F_PUNCHHOLE)")]
    fn test_empty_and_nonempty_keys_differ() {
        let (_dir, mut io) = make_io();
        let c0 = content(&io, 0);
        let (k_empty, k_one) = {
            let mut fsa = &mut io;
            let k_empty = intern_manifest(&mut fsa, &[]);
            let k_one = intern_manifest(&mut fsa, &[c0]);
            (k_empty, k_one)
        };
        assert_ne!(k_empty, k_one);
    }
}
