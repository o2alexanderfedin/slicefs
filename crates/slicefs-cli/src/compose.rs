//! The `App` of the CLI.
//!
//! [`config_from`] and [`app`] are the composition root of `main`: the values
//! of the command line become a `Config`, and the `Config` becomes one `App`.
//!
//! [`current`] is the bridge of Phase 42.1. Plan 08 deletes it. It gives an
//! `App` of the default `Config` to the wrappers that tests still call (a
//! command of `main` gets the `App` of `main` as an argument). It reads no
//! global state and caches nothing: it builds the `App` on each call, which
//! does no IO (the system host ids are read only when a lease needs them).
//! Each `App` has its own S3 backend and so its own cache of S3 handles.

use std::io;
use std::path::PathBuf;

use slicefs::{App, AppBuilder, Config, ConfigError};
use storage_engine::Tuning;

use crate::lease::LeaseSetup;

use crate::store_spec::S3Options;

/// The `Config` of the values of the command line. An S3 endpoint with user
/// info is refused (the error names the key, not the URL).
pub fn config_from(branch: Option<String>, local: Option<PathBuf>, machine_id_file: Option<PathBuf>, s3: &S3Options) -> Result<Config, ConfigError> {
    let mut c = Config::builder().s3_path_style(s3.path_style).s3_allow_http(s3.allow_http);
    if let Some(b) = branch {
        c = c.branch(b);
    }
    if let Some(l) = local {
        c = c.local_dir(l);
    }
    if let Some(f) = machine_id_file {
        c = c.machine_id_file(f);
    }
    if let Some(e) = &s3.endpoint {
        c = c.s3_endpoint(e.clone());
    }
    if let Some(r) = &s3.region {
        c = c.s3_region(r.clone());
    }
    if let Some(f) = &s3.ca_file {
        c = c.s3_ca_file(f.clone());
    }
    c.build()
}

/// The `App` of `config`: the default services, and the S3 backend in a build
/// with the feature `s3`.
pub fn app(config: Config) -> io::Result<App> {
    builder(config).build()
}

/// The builder of [`app`].
fn builder(config: Config) -> AppBuilder {
    #[cfg(feature = "s3")]
    let s3 = config.s3.clone();
    let builder = App::builder(config);
    #[cfg(feature = "s3")]
    let builder = builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3)));
    builder
}

/// [`config_from`] and [`app`] in one call.
pub fn app_from(branch: Option<String>, local: Option<PathBuf>, machine_id_file: Option<PathBuf>, s3: &S3Options) -> io::Result<App> {
    app(config_from(branch, local, machine_id_file, s3).map_err(io::Error::other)?)
}

/// Bridge of Phase 42.1. Plan 08 deletes it. The `App` of the default
/// `Config` (no global read): the default branch, no `--local-dir`, no S3
/// options.
pub fn current() -> io::Result<App> {
    app(Config::default())
}

/// Bridge of Phase 42.1. Plan 08 deletes it, with the fields `times`,
/// `host_ids` and `machine_id_file` of `LeaseSetup`. [`current`], with the
/// side doors of a test in `lease`: its lease times in the `Tuning`, its host
/// ids as the base ids, and its machine id file.
pub fn current_with(lease: &LeaseSetup) -> io::Result<App> {
    let config = config_from(None, None, lease.machine_id_file.clone(), &S3Options::default()).map_err(io::Error::other)?;
    let mut t = Tuning::default();
    lease.apply(&mut t);
    let mut b = builder(config).tuning(t);
    if let Some(ids) = &lease.host_ids {
        b = b.host_ids(ids.clone());
    }
    b.build()
}
