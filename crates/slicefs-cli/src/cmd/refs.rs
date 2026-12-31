//! `slicefs root` and `slicefs pin`: the refs of a store.
//!
//! Each subcommand is one call of a library function of `roots` or `pins`
//! with the `App` first and typed arguments. Only this module names the clap
//! types `RootCmd` and `PinCmd`.

use std::error::Error;

use slicefs::App;
use crate::cli::{Cmd, PinCmd, RootCmd};
use crate::{pins, roots};

use super::{exit_code, fail};

/// Runs `root` or `pin`. A closed stdout (`| head -1`) is no error: the
/// reader wants no more output (exit 0, no message). A give-up on a busy
/// store exits 75 ([`super::EX_TEMPFAIL`]); every other error exits 1.
pub fn run(app: &App, command: Cmd, json: bool) {
    let (name, result) = match command {
        Cmd::Root { cmd } => ("root", root(app, cmd, json)),
        Cmd::Pin { cmd } => ("pin", pin(app, cmd, json)),
        other => unreachable!("not a ref command: {other:?}"),
    };
    if let Err(e) = result {
        if roots::is_broken_pipe(&*e) {
            std::process::exit(0);
        }
        fail(json, name, &e, exit_code(&*e, 1));
    }
}

/// One `slicefs root` subcommand.
fn root(app: &App, cmd: RootCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match cmd {
        RootCmd::Create { store, name } => roots::create(app, &store, name.as_deref(), json),
        RootCmd::List { store, kind } => roots::list(app, &store, kind.map(|k| k.kind()), json),
        RootCmd::Set { .. } | RootCmd::Unset { .. } => roots::refuse_set(),
        RootCmd::Clone { store, source, name, kind } => roots::clone(app, &store, &source, name.as_deref(), kind.kind(), json),
        RootCmd::Keep { store, target, name } => roots::keep(app, &store, &target, name.as_deref(), json),
        RootCmd::Delete { store, target, force } => roots::delete(app, &store, &target, force, json),
        RootCmd::Log { store, target } => roots::log(app, &store, &target, json),
        RootCmd::Commit { store, target, message, snapshot, name } => {
            roots::commit(app, &store, target.as_deref(), message.as_deref(), snapshot, name.as_deref(), json)
        }
        RootCmd::Tar { store, target, out } => roots::tar(app, &store, &target, out.as_deref()),
    }
}

/// One `slicefs pin` subcommand.
fn pin(app: &App, cmd: PinCmd, json: bool) -> Result<(), Box<dyn Error>> {
    match cmd {
        PinCmd::Add { store, hash, from_ref, name, ttl } => pins::add(app, &store, hash.as_deref(), from_ref.as_deref(), name.as_deref(), ttl.as_deref(), json),
        PinCmd::List { store } => pins::list(app, &store, json),
        PinCmd::Rm { store, target } => pins::rm(app, &store, &target, json),
    }
}
