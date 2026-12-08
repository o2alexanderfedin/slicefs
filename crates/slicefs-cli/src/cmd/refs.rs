//! `slicefs root` and `slicefs pin`: the refs of a store.

use slicefs::App;
use slicefs_cli::cli::Cmd;
use slicefs_cli::{pins, roots};

use super::fail;

/// Runs `root` or `pin`. A closed stdout (`| head -1`) is no error: the
/// reader wants no more output (exit 0, no message).
pub fn run(_app: &App, command: Cmd, json: bool) {
    let (name, result) = match command {
        Cmd::Root { cmd } => ("root", roots::run_root(cmd, json)),
        Cmd::Pin { cmd } => ("pin", pins::run_pin(cmd, json)),
        other => unreachable!("not a ref command: {other:?}"),
    };
    if let Err(e) = result {
        if roots::is_broken_pipe(&*e) {
            std::process::exit(0);
        }
        fail(json, name, &e, 1);
    }
}
