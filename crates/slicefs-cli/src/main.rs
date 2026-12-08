//! SliceFS binary entry point: the composition root.
//!
//! `main` parses the arguments, builds the one `Config` from the flags, the
//! variables `SLICEFS_*` and the file of `--config` (module `config_file`),
//! builds the one `App` from it, and gives the command to [`cmd::run`].

mod cmd;
mod config_file;

use clap::{CommandFactory, FromArgMatches};
use slicefs_cli::cli::Cli;
use slicefs::{App, Config};
use slicefs_cli::store_spec;

fn main() {
    // The allocator first, before any thread starts, for every command:
    // the offline ones (seed, gc, rehash, scrub, ...) free large blocks
    // too (#207). `mount` sets it again and logs the value.
    slicefs_cli::alloc_tune::tune_at_start();
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let json = cli.json;
    // The one `Config`: flag > variable > file > default. A bad key or value
    // is an error that names it.
    let config = config_file::load(&matches, &cli, std::env::vars_os()).unwrap_or_else(|why| cmd::fail(json, "", &why, 1));
    // The stores of the command, before it makes a file or a network call: an
    // `s3://` store needs the s3 feature and `--local-dir`.
    if let Err(why) = store_spec::check_stores(&cli.command.stores(), config.host.local_dir.as_deref(), &config.s3) {
        cmd::fail(json, "", &why, 1);
    }
    let app = app(config.clone()).unwrap_or_else(|why| cmd::fail(json, "", &why, 1));
    cmd::run(&app, &config, cli.command, json);
}

/// The one `App` of `config`: the default services, and the S3 backend in a
/// build with the feature `s3`.
fn app(config: Config) -> std::io::Result<App> {
    #[cfg(feature = "s3")]
    let s3 = config.s3.clone();
    let builder = App::builder(config);
    #[cfg(feature = "s3")]
    let builder = builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3)));
    builder.build()
}
