//! SliceFS CLI library — exposes filesystem adapter for integration tests.

pub mod alloc_tune;
pub mod backend;
pub mod branch_read;
pub mod cli;
pub mod collector;
pub mod compose;
pub mod commit_timer;
pub mod content;
pub(crate) mod ctl;
pub mod filesystem;
pub mod expiry;
pub mod flusher;
pub mod follow;
mod fuse_callbacks;
#[doc(hidden)]
pub mod handlers;
pub mod header;
pub mod host;
pub mod lease;
pub mod locks;
pub mod open;
pub mod oplog;
pub mod overlay;
pub mod pins;
pub mod pool;
pub mod gc;
#[cfg(target_os = "macos")]
pub mod fuset_watch;
pub mod mount;
pub(crate) mod mount_target;
pub mod rehash;
pub mod roots;
pub mod scrub;
pub mod seed;
pub mod signals;
pub mod stats;
pub mod stop;
pub mod store_spec;
pub(crate) mod util;
pub mod unmount;
