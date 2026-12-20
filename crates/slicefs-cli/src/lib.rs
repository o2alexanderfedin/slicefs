//! SliceFS CLI library: the flag parser, the config file, the commands and the
//! entry [`run_main`] of the binary (a program that embeds SliceFS calls it with
//! its own `App`), and the file system of
//! the crate `slicefs` under the old paths (`slicefs_cli::mount`, ...), for
//! the tests and the examples of this crate.

pub use slicefs::*;

/// The FUSE-T backend of a mount (`slicefs::fuset_backend`). This name wins
/// over `slicefs::backend` (the store backends) of the glob above.
pub use slicefs::fuset_backend as backend;

pub mod cli;
pub mod cmd;
pub mod config_file;

use clap::{CommandFactory, FromArgMatches};

/// The whole `slicefs` program, for a binary that embeds SliceFS: parses the
/// arguments, builds the one `Config` (flag > variable `SLICEFS_*` > file of
/// `--config` > default), builds the `App` with `make_app`, and runs the
/// command. A failure prints its error and exits. Use [`default_app`] for
/// the services of the `slicefs` binary, or give your own `App`.
pub fn run_main(make_app: impl FnOnce(Config) -> std::io::Result<App>) {
    // The allocator first, before any thread starts, for every command:
    // the offline ones (seed, gc, rehash, scrub, ...) free large blocks
    // too (#207). `mount` sets it again and logs the value.
    alloc_tune::tune_at_start();
    let matches = cli::Cli::command().get_matches();
    let cli = cli::Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    let json = cli.json;
    // The one `Config`: flag > variable > file > default. A bad key or value
    // is an error that names it. `report` is the exception (review WR-01):
    // it leaves a bad source out and prints only the word of
    // `config.status`, because its output goes into a public issue.
    let (config, config_status) = if matches!(cli.command, cli::Cmd::Report { .. }) {
        config_file::load_report(&matches, &cli, std::env::vars_os())
    } else {
        let config = config_file::load(&matches, &cli, std::env::vars_os()).unwrap_or_else(|why| cmd::fail(json, "", &why, 1));
        (config, config_file::ConfigStatus::Ok)
    };
    // The stores of the command, before it makes a file or a network call: an
    // `s3://` store needs the s3 feature and `--local-dir`.
    if let Err(why) = store_spec::check_stores(&cli.command.stores(), config.host.local_dir.as_deref(), &config.s3) {
        cmd::fail(json, "", &why, 1);
    }
    let app = make_app(config.clone()).unwrap_or_else(|why| cmd::fail(json, "", &why, 1));
    match cli.command {
        cli::Cmd::Report { store } => cmd::report(&app, &config, &store, json, config_status),
        command => cmd::run(&app, &config, command, json),
    }
}

/// The `App` of the `slicefs` binary for `config`: the default services, and
/// the S3 backend in a build with the feature `s3`.
pub fn default_app(config: Config) -> std::io::Result<App> {
    #[cfg(feature = "s3")]
    let s3 = config.s3.clone();
    let builder = App::builder(config);
    #[cfg(feature = "s3")]
    let builder = builder.backend(std::sync::Arc::new(slicefs::backend::S3Backend::new(s3)));
    builder.build()
}
