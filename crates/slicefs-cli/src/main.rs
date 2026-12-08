//! SliceFS binary entry point.
//!
//! Parses the CLI arguments and dispatches to the appropriate subcommand.

mod config_file;

use slicefs_cli::{cli, compose, gc, host, mount, pins, rehash, roots, scrub, seed, stats, store_spec, unmount};
use clap::Parser;
use cli::{Cli, Cmd};

/// The `--json` error line: one JSON object, with the message escaped
/// (quotes, backslashes, newlines and control characters).
fn json_error(e: &dyn std::error::Error) -> String {
    serde_json::json!({ "error": e.to_string() }).to_string()
}

fn main() {
    // The allocator first, before any thread starts, for every command:
    // the offline ones (seed, gc, rehash, scrub, ...) free large blocks
    // too (#207). `mount` sets it again and logs the value.
    slicefs_cli::alloc_tune::tune_at_start();
    let cli = Cli::parse();
    let json = cli.json;
    let (branch, local_dir) = (cli.branch.clone(), cli.local_dir.clone());
    host::select(branch.clone(), local_dir.clone(), cli.machine_id_file.clone());
    let s3 = store_spec::S3Options {
        endpoint: cli.s3_endpoint.clone(),
        region: cli.s3_region.clone(),
        path_style: cli.s3_path_style,
        allow_http: cli.s3_allow_http,
        ca_file: cli.s3_ca_file.clone(),
    };
    // The stores of the command, before it makes a file or a network call: an
    // `s3://` store needs the s3 feature and `--local-dir`.
    if let Err(why) = store_spec::check_stores(&cli.command.stores(), local_dir.as_deref(), &s3) {
        if json {
            eprintln!("{}", serde_json::json!({ "error": why }));
        } else {
            eprintln!("slicefs error: {why}");
        }
        std::process::exit(1);
    }
    // The composition root: the values of the command line become one
    // `Config`, and the `Config` one `App`. The commands that get the `App`
    // open their stores through it.
    let app = compose::config_from(branch.clone(), local_dir.clone(), host::machine_id_file(), &s3)
        .map_err(std::io::Error::other)
        .and_then(compose::app);
    store_spec::select(s3);
    let app = match app {
        Ok(app) => app,
        Err(why) => {
            if json {
                eprintln!("{}", json_error(&why));
            } else {
                eprintln!("slicefs error: {why}");
            }
            std::process::exit(1);
        }
    };

    let dirty = cli.command.dirty_config();
    match cli.command {
        Cmd::Mount { mountpoint, store, noatime, allow_other, cache_size, wal_strategy, backend, force, commit_interval, gc_interval, compression, hash, chunk_profile, workers, meta_cache_size, root, commit, temp, force_takeover, read_only, follow_interval, .. } => {
            let dirty = dirty.expect("mount has dirty values");
            if let Err(e) = mount::run_mount(
                &store,
                &mountpoint,
                noatime,
                allow_other,
                cache_size,
                wal_strategy.as_deref(),
                backend.as_deref(),
                force,
                commit_interval,
                gc_interval,
                compression,
                hash.as_deref(),
                chunk_profile,
                dirty,
                workers,
                meta_cache_size,
                root.as_deref(),
                commit.as_deref(),
                temp,
                branch.as_deref(),
                local_dir.as_deref(),
                json,
                force_takeover,
                read_only,
                follow_interval,
            ) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs mount error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Unmount { mountpoint, store } => {
            if let Err(e) = unmount::run_unmount(&mountpoint, store.as_deref()) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs unmount error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Seed { store, source_dir, hash, chunk_profile, boundary_salt, format_line } => {
            if let Err(e) = seed::run_seed_full(&store, &source_dir, hash.as_deref(), chunk_profile, boundary_salt, &format_line) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs seed error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Gc { store, grace, name_grace, stay, .. } => {
            let opts = gc::GcOptions { grace: std::time::Duration::from_secs(grace), name_grace: std::time::Duration::from_secs(name_grace), stay: std::time::Duration::from_secs(stay), ..gc::GcOptions::default() };
            if let Err(e) = gc::run_gc(&store, &opts) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs gc error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Rehash { to, chunk_profile, dry_run, src, dst } => {
            if let Err(e) = rehash::run_rehash(&src, dst.as_deref(), to.as_deref(), chunk_profile, dry_run) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs rehash error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Stats { store } => {
            if let Err(e) = stats::run_stats(&app, &store, json) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs stats error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Scrub { store } => {
            if let Err(e) = scrub::run_scrub(&store, json) {
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs scrub error: {e}");
                }
                // 1: damage found; 2: scrub could not run (no store, a
                // refused store or header, segments that do not load, a
                // temp file error of a sorter).
                let code = if e.downcast_ref::<scrub::DamageFound>().is_some() { 1 } else { 2 };
                std::process::exit(code);
            }
        }
        Cmd::Root { cmd } => {
            if let Err(e) = roots::run_root(cmd, json) {
                // A closed stdout (`| head -1`): the reader wants no more
                // output. Not an error of the command (exit 0, no message).
                if roots::is_broken_pipe(&*e) {
                    std::process::exit(0);
                }
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs root error: {e}");
                }
                std::process::exit(1);
            }
        }
        Cmd::Pin { cmd } => {
            if let Err(e) = pins::run_pin(cmd, json) {
                // A closed stdout (`| head -1`): the reader wants no more
                // output. Not an error of the command (exit 0, no message).
                if roots::is_broken_pipe(&*e) {
                    std::process::exit(0);
                }
                if json {
                    eprintln!("{}", json_error(&*e));
                } else {
                    eprintln!("slicefs pin error: {e}");
                }
                std::process::exit(1);
            }
        }
    }
}
