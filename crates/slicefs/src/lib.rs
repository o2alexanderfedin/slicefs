//! SliceFS as a library, configured in code.
//!
//! One composition root builds the services: `main` of the CLI, or the code of
//! a library user. It builds a [`Config`] (data only) and one [`App`] (the
//! services), and gives the `App` to the code that needs a service. Every
//! engine store is built by one function, [`StoreOpener::open_store`].
//! See ADR 0002 (`docs/design/adr/0002-composition-root.md`).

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
