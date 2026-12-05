//! Metadata engine for SliceFS — inode table, directory entries, file manifests,
//! xattrs.
//!
//! This crate provides concrete implementations of the metadata traits defined
//! in `slicefs-traits`. The nodes are stored in the chunk store
//! (`store_io`), next to the file content.

pub mod commit;
pub mod head;
pub mod inode;
pub mod kinds;
pub mod refs;
pub mod inode_alloc;
mod dirent;
pub mod manifest;
pub mod manifest_pages;
pub mod xattr;
pub mod store;
pub mod store_io;
pub mod segment;
pub mod wal;
pub mod mount_lock;
pub mod gc;
pub mod rehash;
pub mod registry;
mod pmap;
#[doc(hidden)]
pub mod testkit;
