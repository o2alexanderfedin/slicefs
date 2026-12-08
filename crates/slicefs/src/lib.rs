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

pub use app::{App, AppBuilder, Hashers, HostPlaces, StoreOpener};
pub use backend::{Backend, DirBackend, Parts};
pub use config::{Config, ConfigBuilder, ConfigError, GcConfig, HostConfig, MountConfig, S3Config};
pub use location::Location;
pub use opener::OpenMode;
