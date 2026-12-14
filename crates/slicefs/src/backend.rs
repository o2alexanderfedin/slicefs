//! The kinds of storage that an engine store can be on.
//!
//! A new kind is a new implementation of [`Backend`], given to
//! [`crate::AppBuilder::backend`]. No edit of [`crate::App`] is necessary.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use storage::{FileSync, SharedPacks, Values};

use crate::location::{self, Location};

/// The steps that only a store in a directory has (functions of the directory
/// backend; no trait method).
pub mod dir;
#[cfg(feature = "s3")]
pub mod s3;
#[cfg(feature = "s3")]
pub use s3::S3Backend;

/// The parts of an engine store that a backend gives.
pub struct Parts {
    pub packs: Arc<dyn SharedPacks>,
    pub values: Arc<dyn Values>,
    /// The folder of the temporary files of this machine.
    pub scratch: PathBuf,
}

/// A kind of storage.
pub trait Backend: Send + Sync {
    /// The URL scheme that this backend serves (`""` for a directory).
    fn scheme(&self) -> &str;
    /// The bytes that name the place of the store. A keyed digest of them
    /// names the host-local folder of the store in `--local-dir`
    /// ([`location::digest_name`]).
    fn home_key(&self, at: &Location) -> Vec<u8>;
    /// Connects to the store at `at`. `home` is the host-local folder of the
    /// store.
    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts>;
}

/// The stores in a directory of a local disk: the packs and the values in a
/// `SharedDir` (one for each directory of a process), and the temporary files
/// in `local/scratch` of the directory (as `chunk_store::engine::dir_store`).
#[derive(Debug, Default, Clone, Copy)]
pub struct DirBackend;

impl Backend for DirBackend {
    fn scheme(&self) -> &str {
        ""
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        match at {
            Location::Dir(dir) => location::dir_key(dir),
            Location::Url { scheme, bucket, prefix } => location::url_key(scheme, &[bucket, prefix]),
        }
    }

    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts> {
        self.connect_with(at, home, FileSync::Full)
    }
}

impl DirBackend {
    /// [`Backend::connect`] with the sync `sync` of the store files
    /// (`FileSync::Skip` only for a test in a temporary folder).
    pub fn connect_with(&self, at: &Location, _home: &Path, sync: FileSync) -> io::Result<Parts> {
        let Location::Dir(dir) = at else {
            return Err(io::Error::other(format!("{} is not a directory", at.path().display())));
        };
        let store = chunk_store::engine::dir_store_with(dir, sync).map_err(io::Error::other)?;
        Ok(Parts { packs: store.packs, values: store.values, scratch: store.scratch })
    }
}

/// The directory backend of an [`App`](crate::App) with a `FileSync` that
/// is not the default ([`AppBuilder::file_sync`](crate::AppBuilder::file_sync)).
pub(crate) struct DirBackendWith(pub(crate) FileSync);

impl Backend for DirBackendWith {
    fn scheme(&self) -> &str {
        DirBackend.scheme()
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        DirBackend.home_key(at)
    }

    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts> {
        DirBackend.connect_with(at, home, self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_store_has_its_scratch_in_local() {
        let dir = tempfile::tempdir().unwrap();
        let at = Location::Dir(dir.path().join("store"));
        let parts = DirBackend.connect(&at, Path::new("/nonexistent/home")).unwrap();
        assert_eq!(parts.scratch, dir.path().join("store").join("local").join("scratch"));
        assert!(!Path::new("/nonexistent/home").exists(), "a directory store makes no home folder");
        assert_eq!(DirBackend.home_key(&at), location::dir_key(&dir.path().join("store")));
        let url = Location::Url { scheme: "s3".into(), bucket: "b".into(), prefix: "p".into() };
        assert!(DirBackend.connect(&url, dir.path()).is_err());
    }
}
