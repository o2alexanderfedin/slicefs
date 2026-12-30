//! SliceFS as a library, configured in code.
//!
//! One composition root builds the services: `main` of the CLI, or the code of
//! a library user. It builds a [`Config`] (data only) and one [`App`] (the
//! services), and gives the `App` to the code that needs a service. Every
//! engine store is built by one function, [`StoreOpener::open_store`].
//! See ADR 0002 (`docs/design/adr/0002-composition-root.md`).
//!
//! A program configures SliceFS in code. There is no flag parser, no
//! environment and no configuration file:
//!
//! ```
//! use std::time::Duration;
//! use slicefs::{App, Config, HostPlaces, Location, OpenMode, StoreOpener};
//! use storage_engine::{BranchLog, DirHome, OpenOptions, Reader, Tuning};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let dir = tempfile::tempdir()?;
//! let config = Config::builder()
//!     .branch("lib")
//!     .local_dir(dir.path().join("local"))
//!     .build()?;
//! let app = App::builder(config)
//!     .tuning(Tuning { expire: Duration::from_secs(60), ..Tuning::default() })
//!     .build()?;
//! let at = Location::Dir(dir.path().join("store"));
//! let store = app.open_store(&at, &OpenMode::bare())?;
//!
//! // Open the branch, put an object, commit.
//! let home = DirHome::with_ids(&app.journal_dir(&at, None), app.host_ids(&at, None)?);
//! let (writer, log) = BranchLog::open_with(&store, &app.branch()?, &home, &OpenOptions::default())?;
//! let id = writer.put(b"hello")?;
//! log.commit(&writer, id, 0, b"", None)?;
//! drop((writer, log));
//!
//! assert_eq!(Reader::open_branch(&store, "lib", false)?.get(&id)?, b"hello");
//! # Ok(())
//! # }
//! ```
//!
//! This store has no SliceFS header, so the CLI does not open it.

pub mod app;
pub mod backend;
pub mod config;
pub mod host;
pub mod location;
pub mod opener;

// The file system: the mount, the commands and their helpers. They were the
// library of `slicefs-cli` before plan 42.1-09; `slicefs-cli` re-exports them.
pub mod alloc_tune;
pub mod branch_read;
pub mod collector;
pub mod commit_timer;
pub mod content;
pub(crate) mod ctl;
pub(crate) mod store_host;
pub mod filesystem;
pub mod expiry;
pub mod flusher;
pub mod follow;
mod fuse_callbacks;
/// FUSE-T backend detection (macOS); `slicefs_cli::backend` names it too.
pub mod fuset_backend;
#[doc(hidden)]
pub mod handlers;
pub mod header;
pub mod import;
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
pub mod report;
pub mod request;
pub mod retry;
pub mod roots;
pub mod scrub;
pub mod seed;
pub mod signals;
pub mod spill_map;
pub mod stats;
pub mod step_policy;
pub mod stop;
pub mod store_create;
pub mod store_spec;
pub mod tar;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod test_flow;
pub(crate) mod util;
pub mod unmount;
#[cfg(all(test, not(loom)))]
mod patient_wait_tests;

pub use app::{App, AppBuilder, CollectorService, Hashers, HostPlaces, MountServices, RecoveryHook, RecoveryPoint, StoreOpener};
pub use backend::{Backend, DirBackend, Parts};
pub use storage::FileSync;
pub use config::{Config, ConfigBuilder, ConfigError, GcConfig, HostConfig, MountConfig, S3Config, StepFallback, WriteConfig};
pub use location::Location;
pub use opener::OpenMode;
pub use storage_engine::{Clock, InScope, LoopTrack, ManualClock, SliceScope, SystemClock};

/// True when the error `e` says that the store is busy: somewhere in its
/// chain there is a [`MetaError::Busy`](slicefs_traits::metadata::MetaError::Busy),
/// a busy error of the chunk store (`chunk_store::is_store_busy`), or a busy
/// error of the storage engine (`storage_engine::Error::Busy`: an upload wait
/// gave up; the error of a gc round). The caller can try the same call again
/// later (owner answer Q2 of Phase 71: the CLI exits 75, `EX_TEMPFAIL`, for
/// such an error). The other engine kinds with "busy" in their name
/// (`CollectorBusy`, `BranchBusy`) are not a busy store.
///
/// It walks the chain with `source()`. `io::Error::source` skips the error
/// that an `io::Error` wraps, so at each `io::Error` it also walks on from
/// `get_ref()`. A stop or a shutdown during a busy wait is not busy: those
/// errors have no busy error in their chain.
///
/// For the workspace only (the CLI and the tests). Not a stable API.
#[doc(hidden)]
pub fn is_busy_error(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut next = Some(e);
    while let Some(e) = next {
        if matches!(e.downcast_ref::<slicefs_traits::metadata::MetaError>(), Some(slicefs_traits::metadata::MetaError::Busy { .. }))
            || matches!(e.downcast_ref::<storage_engine::Error>(), Some(storage_engine::Error::Busy(_)))
            || chunk_store::is_store_busy(e)
        {
            return true;
        }
        if let Some(inner) = e.downcast_ref::<std::io::Error>().and_then(std::io::Error::get_ref)
            && is_busy_error(inner)
        {
            return true;
        }
        // `TarError::Io` is transparent: its `source()` is the source of the
        // `io::Error`, which skips the store error inside it (plan 71-15).
        if let Some(crate::tar::canon::TarError::Io(io)) = e.downcast_ref::<crate::tar::canon::TarError>()
            && is_busy_error(io)
        {
            return true;
        }
        next = e.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use storage_engine::Error;

    use super::is_busy_error;

    /// A busy error of the storage engine (`storage_engine::Error::Busy`: a
    /// put or a flush gave up on its upload wait) is busy, also as the source
    /// of another error and inside an `io::Error`. The other kinds of the
    /// engine that have "busy" in their name are not: another collector
    /// (`CollectorBusy`), another writer of the branch (`BranchBusy`), a stop
    /// and a lost lease. A gc round gives its error as an engine error, so
    /// `slicefs gc` exits 75 only through this rule.
    #[test]
    fn an_engine_busy_error_is_busy_and_the_other_engine_kinds_are_not() {
        let busy = Error::Busy(Duration::from_secs(60));
        assert!(is_busy_error(&busy), "{busy}");
        let wrapped = std::io::Error::other(Error::Busy(Duration::from_secs(10)));
        assert!(is_busy_error(&wrapped), "{wrapped}");
        for other in [Error::CollectorBusy, Error::BranchBusy, Error::Stopped, Error::LeaseLost, Error::NotFound] {
            assert!(!is_busy_error(&other), "{other} is not busy");
        }
    }
}
