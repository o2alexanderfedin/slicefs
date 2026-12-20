//! The commands of the `slicefs` binary.
//!
//! [`crate::run_main`] builds the one `Config` ([`crate::config_file::load`]) and the one
//! `App`, and [`run`] gives the command to the function of its group:
//! [`mount`] (mount, unmount), [`store`] (store create), [`offline`] (seed,
//! import, gc, rehash, stats, scrub, report)
//! and [`refs`] (root, pin). Each function gets the `App` and the `Config` as
//! arguments.

mod mount;
mod offline;
mod refs;
mod store;

use slicefs::{App, Config};
use crate::cli::Cmd;

/// Runs `command`. A command that fails prints its error and exits (see
/// [`fail`]).
pub fn run(app: &App, config: &Config, command: Cmd, json: bool) {
    match command {
        c @ (Cmd::Mount { .. } | Cmd::Unmount { .. }) => mount::run(app, config, c, json),
        c @ (Cmd::Root { .. } | Cmd::Pin { .. }) => refs::run(app, c, json),
        Cmd::Store { cmd } => store::run(app, cmd, json),
        c => offline::run(app, config, c, json),
    }
}

/// Runs `slicefs report <store>` with the state of the config load
/// ([`crate::config_file::load_report`]): `config.status` prints its word.
pub fn report(app: &App, config: &Config, store: &std::path::Path, json: bool, config_status: crate::config_file::ConfigStatus) {
    offline::report(app, config, store, json, config_status);
}

/// Prints the error `e` and exits with `code`: the line
/// `slicefs NAME error: ...` (`slicefs error: ...` when `name` is empty), or
/// with `--json` one JSON object `{"error": "..."}` (the message escaped).
pub fn fail(json: bool, name: &str, e: &dyn std::fmt::Display, code: i32) -> ! {
    if json {
        eprintln!("{}", serde_json::json!({ "error": e.to_string() }));
    } else if name.is_empty() {
        eprintln!("slicefs error: {e}");
    } else {
        eprintln!("slicefs {name} error: {e}");
    }
    std::process::exit(code)
}
