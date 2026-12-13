//! The commands that work on a store with no mount: `seed`, `gc`, `rehash`,
//! `stats` and `scrub`.

use std::time::Duration;

use slicefs::{App, Config};
use crate::cli::Cmd;
use crate::{gc, rehash, scrub, seed, stats};

use super::fail;

/// Runs `seed`, `gc`, `rehash`, `stats` or `scrub`. `gc` takes the keys of
/// `config.gc` for the flags that the user did not give.
pub fn run(app: &App, config: &Config, command: Cmd, json: bool) {
    match command {
        Cmd::Seed { store, source_dir, hash, chunk_profile, boundary_salt, format_line, name, dedup_from, jobs, tar_view } => {
            let jobs = jobs.map(usize::from);
            let opts = seed::SeedOptions { hash, profile: chunk_profile, salt: boundary_salt, lines: format_line, name, dedup_from, jobs, tar_view, ..seed::SeedOptions::default() };
            if let Err(e) = seed::run_seed_opts(app, &store, &source_dir, &opts) {
                fail(json, "seed", &e, 1);
            }
        }
        Cmd::Gc { store, grace, name_grace, stay, .. } => {
            // `config.gc` holds a flag that the user gave (config_file::load).
            let grace = config.gc.grace.unwrap_or(grace);
            let name_grace = config.gc.name_grace.unwrap_or(name_grace);
            let opts = gc::GcOptions { grace: Duration::from_secs(grace), name_grace: Duration::from_secs(name_grace), stay: Duration::from_secs(stay) };
            if let Err(e) = gc::run_gc(app, &store, &opts) {
                fail(json, "gc", &e, 1);
            }
        }
        Cmd::Rehash { to, chunk_profile, dry_run, src, dst } => {
            if let Err(e) = rehash::run_rehash(app, &src, dst.as_deref(), to.as_deref(), chunk_profile, dry_run) {
                fail(json, "rehash", &e, 1);
            }
        }
        Cmd::Stats { store } => {
            if let Err(e) = stats::run_stats(app, &store, json) {
                fail(json, "stats", &e, 1);
            }
        }
        Cmd::Scrub { store } => {
            if let Err(e) = scrub::run_scrub(app, &store, json) {
                // 1: damage found; 2: scrub could not run (no store, a
                // refused store or header, segments that do not load, a
                // temp file error of a sorter).
                let code = if e.downcast_ref::<scrub::DamageFound>().is_some() { 1 } else { 2 };
                fail(json, "scrub", &e, code);
            }
        }
        other => unreachable!("not an offline command: {other:?}"),
    }
}
