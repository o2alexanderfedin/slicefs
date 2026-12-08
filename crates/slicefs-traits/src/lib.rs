//! Metadata trait contracts and the object key of SliceFS.
//!
//! The crates `metadata`, `slicefs`, `slicefs-cli` and `prolly-bench` use
//! these types.
//!
//! # Metadata traits
//!
//! - [`MetadataStore`] — Full inode CRUD, directory, manifest, xattr operations
//! - [`MetaError`] — Typed error enum for metadata operations
//! - [`InodeMeta`] — POSIX inode fields (plain data; serialization in `metadata` crate)
//! - [`InodeId`] — Inode number type alias (`u64`)
//! - [`DirEntry`] — Directory entry (name + inode number)
//!
//! # Object key
//!
//! - [`ObjectKey`] — Tagged, content-addressed key of a metadata node or file content
//! - [`TAG_BYTES`], [`DIGEST_BYTES`], [`KEY_BYTES`] — The sizes of the key and its parts

pub mod key;
pub mod metadata;

pub use key::*;
pub use metadata::*;
