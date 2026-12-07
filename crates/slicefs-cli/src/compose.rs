//! The `App` of the CLI.
//!
//! [`config_from`] and [`app`] are the composition root of `main`: the values
//! of the command line become a `Config`, and the `Config` becomes one `App`.
//!
//! [`current`] is the bridge of Phase 42.1. Plan 08 deletes it. It gives an
//! `App` built from the old globals (`host::select`, `store_spec::select`) to
//! the code that does not get one as an argument yet. It caches nothing: it
//! builds the `App` on each call, which does no IO (the system host ids are
//! read only when a lease needs them; the S3 handles stay cached in the S3
//! backend).

use std::io;
use std::path::PathBuf;

use slicefs::{App, Config, ConfigError};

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
    #[cfg(feature = "s3")]
    let s3 = config.s3.clone();
    let builder = App::builder(config);
    #[cfg(feature = "s3")]
    let builder = builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3)));
    builder.build()
}

/// [`config_from`] and [`app`] in one call.
pub fn app_from(branch: Option<String>, local: Option<PathBuf>, machine_id_file: Option<PathBuf>, s3: &S3Options) -> io::Result<App> {
    app(config_from(branch, local, machine_id_file, s3).map_err(io::Error::other)?)
}

/// Bridge of Phase 42.1. Plan 08 deletes it. The `App` of the old globals: the
/// choices of `host::select` (the machine id file also from its variable) and
/// of `store_spec::select`.
pub fn current() -> io::Result<App> {
    app_from(crate::host::selected_branch_option(), crate::host::selected_local(), crate::host::machine_id_file(), &crate::store_spec::selected_s3())
}
