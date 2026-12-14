//! The kinds of the objects that SliceFS keeps in the engine.
//!
//! The engine stores no kind with an object. The kind of an object comes from
//! the object that links to it: a commit has the kind of its root, the root
//! record names the kind of each map, and so on. [`crate::refs::SliceRefs`]
//! gives the links of an object from its kind and its bytes, and the front
//! (`ChunkStore::put_kind`) uses the same function when it writes a node.
//!
//! These numbers are persisted. They are in the packs through the links that
//! the collector follows, and in the branch and tag records through
//! `Commit.kind`. A change loses data at the next collection. The test
//! `the_kind_numbers_are_fixed` (`tests/slice_refs_tests.rs`) fails when one
//! of them changes.
//!
//! | Kind | Object | Links (kind of the target) |
//! |---|---|---|
//! | 0 | a chunk of user data | none |
//! | 1 | an SFM1 node of a file | level 0: chunks (0). Higher levels: SFM1 nodes (1) |
//! | 2 | a commit (`slicefs-commit-v1`), one object | the root record (3). A commit of version 2 also links the root of its tar view, an SFM1 node (1). Parents are weak links and are not followed |
//! | 3 | the root record, one object | the four map roots: inode (7), dir (8), manifest (4), xattr (6), in the order of the record |
//! | 4 | a prolly node of the manifest map | internal: children (4). Leaf: the value of each entry (9), the root page of a manifest list |
//! | 5 | retired: a prolly node of the reference-count map, removed by #165. The number is never used again | an object of this kind is `Corrupt` (unknown kind) |
//! | 6 | a prolly node of the xattr map | internal: children (6). Leaf: the key of each spilled value (1) |
//! | 7 | a prolly node of the inode map | internal: children (7). Leaf: none |
//! | 8 | a prolly node of the dir map | internal: children (8). Leaf: none |
//! | 9 | a page of a manifest list, one object of at most 64 KiB | level 0: each content key (1). Higher levels: each page of the level below (9). The key ZERO (a put that failed) is no link |
//! | 10 | the FORMAT text | none. Plan 41-16 |
//! | 11 | retired: the head record of plans 41-17 to 41-29. The number is never used again | an object of this kind is `Corrupt` |

/// A chunk of user data. It has no links.
pub const K_CHUNK: u8 = 0;
/// An SFM1 node of a file (`chunk_store::file`). `chunk-store` has the literal
/// `1` (it cannot name this crate), and a test checks that they are equal.
pub const K_SFM: u8 = 1;
/// A commit object (`slicefs-commit-v1`).
pub const K_COMMIT: u8 = 2;
/// The root record: the roots of the four maps.
pub const K_ROOT: u8 = 3;
/// A prolly node of the manifest map.
pub const K_MAP_MANIFEST: u8 = 4;
// 5 is not used: it was the prolly node of the reference-count map (#165).
/// A prolly node of the xattr map.
pub const K_MAP_XATTR: u8 = 6;
/// A prolly node of the inode map.
pub const K_MAP_INODE: u8 = 7;
/// A prolly node of the dir map.
pub const K_MAP_DIR: u8 = 8;
/// A page of the manifest list.
pub const K_MANIFEST_PAGE: u8 = 9;
/// The FORMAT text of the store.
pub const K_FORMAT: u8 = 10;
/// Retired (the head record of an earlier plan): the number is reserved and
/// an object of this kind is `Corrupt` (`SliceRefs`).
pub const K_HEAD: u8 = 11;

/// The kind of the nodes of a map tree, from its place in the store.
pub(crate) fn map_kind(site: chunk_store::lock_stats::Site) -> u8 {
    use chunk_store::lock_stats::Site;
    match site {
        Site::ManifestData => K_MAP_MANIFEST,
        Site::XattrData => K_MAP_XATTR,
        Site::InodeData => K_MAP_INODE,
        Site::DirData => K_MAP_DIR,
        // Not a map tree: no links are known.
        _ => K_CHUNK,
    }
}
