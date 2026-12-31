//! `slicefs store create`: make a new store, one time
//! ([`slicefs::store_create`]).

use slicefs::store_create::{self, Outcome, Request};
use slicefs::App;
use crate::cli::StoreCmd;

use super::{exit_code, fail};

/// Runs one `slicefs store` subcommand. The result line goes to stdout; the
/// note of a store that exists goes to stderr. A refusal exits with 1. The
/// command never waits on a busy store, so its help names no 75 (plan
/// 71-16); its code still goes through `exit_code`, as at each fail site
/// (owner answer Q2 of Phase 71).
pub fn run(app: &App, cmd: StoreCmd, json: bool) {
    let StoreCmd::Create { store, hash, chunk_profile, boundary_salt, format_line } = cmd;
    let want = Request { hash: hash.as_deref(), profile: chunk_profile, salt: boundary_salt, lines: &format_line };
    match store_create::create(app, &store, &want) {
        Ok(outcome) => {
            if let Outcome::Exists(_) = outcome {
                eprintln!("store exists, same settings: nothing was written");
            }
            println!("{}", outcome.line());
        }
        Err(e) => fail(json, "store create", &e, exit_code(&e, 1)),
    }
}
