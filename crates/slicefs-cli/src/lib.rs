//! SliceFS CLI library: the flag parser of the binary, and the file system of
//! the crate `slicefs` under the old paths (`slicefs_cli::mount`, ...), for
//! the tests and the examples of this crate.

pub use slicefs::*;

/// The FUSE-T backend of a mount (`slicefs::fuset_backend`). This name wins
/// over `slicefs::backend` (the store backends) of the glob above.
pub use slicefs::fuset_backend as backend;

pub mod cli;
