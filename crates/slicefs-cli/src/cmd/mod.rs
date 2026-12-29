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

/// The exit code of a command that gave up on a busy store: "the store is
/// busy, try again" (owner answer Q2 of Phase 71). It is `EX_TEMPFAIL` of
/// `sysexits.h`, the standard code for a temporary failure. It is apart
/// from 1 (a real failure), 2 (usage) and 3 (`slicefs gc`).
pub const EX_TEMPFAIL: i32 = 75;

/// The exit code for the error `e` of a command: [`EX_TEMPFAIL`] when the
/// chain of `e` says that the store is busy (`slicefs::is_busy_error`: a
/// `MetaError::Busy` or a busy error of the chunk store, also inside an
/// `io::Error`), else `default`. A stop by a signal is not busy: it keeps
/// `default`.
pub fn exit_code(e: &(dyn std::error::Error + 'static), default: i32) -> i32 {
    if slicefs::is_busy_error(e) { EX_TEMPFAIL } else { default }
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

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Duration;

    use slicefs_traits::metadata::MetaError;

    use super::{exit_code, EX_TEMPFAIL};

    /// The busy error of a store wait that ended at the stall limit, as the
    /// chunk store gives it.
    fn store_busy() -> chunk_store::Error {
        chunk_store::test_busy_error(Duration::from_secs(60), true)
    }

    /// Owner answer Q2: a `MetaError::Busy` (with no store error as its
    /// source, so only the type tells it) gives 75.
    #[test]
    fn exit_code_of_meta_error_busy_is_75() {
        assert_eq!(EX_TEMPFAIL, 75);
        let busy: Box<dyn Error> = Box::new(MetaError::busy(Some(Duration::from_secs(60)), None));
        assert_eq!(exit_code(&*busy, 1), 75);
        let unknown: Box<dyn Error> = Box::new(MetaError::busy_unknown());
        assert_eq!(exit_code(&*unknown, 1), 75);
    }

    /// The busy fact is found deep in a chain: a `MetaError::Busy` in an
    /// `io::Error` (whose `source` skips it), a busy error of the chunk store
    /// bare and in an `io::Error`, and the busy rehash error of Plan 71-04.
    #[test]
    fn exit_code_finds_busy_deep_in_a_chain() {
        let wrapped: Box<dyn Error> = Box::new(std::io::Error::other(MetaError::busy(Some(Duration::from_secs(7)), None)));
        assert_eq!(exit_code(&*wrapped, 1), 75);
        let bare: Box<dyn Error> = Box::new(store_busy());
        assert_eq!(exit_code(&*bare, 1), 75);
        let in_io: Box<dyn Error> = Box::new(std::io::Error::other(store_busy()));
        assert_eq!(exit_code(&*in_io, 1), 75);
        let rehash: Box<dyn Error> = Box::new(metadata::rehash::RehashError::Io(std::io::Error::other(MetaError::busy(Some(Duration::from_secs(60)), None))));
        assert_eq!(exit_code(&*rehash, 1), 75);
        let meta_io: Box<dyn Error> = Box::new(MetaError::Io(std::io::Error::other(MetaError::busy_unknown())));
        assert_eq!(exit_code(&*meta_io, 2), 75);
    }

    /// T-71-21: a stop during a busy wait is not busy. The give-up of a
    /// retry at a stop is an `Interrupted` error (`GiveUp::Stopped`), and it
    /// keeps the default code.
    #[test]
    fn exit_code_of_a_stop_is_not_75() {
        let stopped = || MetaError::Io(std::io::Error::new(std::io::ErrorKind::Interrupted, "the commit was not made: a stop signal came while the store was busy"));
        let e: Box<dyn Error> = Box::new(stopped());
        assert_eq!(exit_code(&*e, 1), 1);
        let in_io: Box<dyn Error> = Box::new(std::io::Error::other(stopped()));
        assert_eq!(exit_code(&*in_io, 1), 1);
    }

    /// Every other error keeps the default code: a text, another
    /// `MetaError`, and an `io::Error` of kind `TimedOut` that is not a store
    /// wait.
    #[test]
    fn exit_code_of_other_errors_is_the_default() {
        let text: Box<dyn Error> = "commit failed: no such ref".into();
        assert_eq!(exit_code(&*text, 1), 1);
        assert_eq!(exit_code(&*text, 3), 3);
        let not_found: Box<dyn Error> = Box::new(MetaError::NotFound(7));
        assert_eq!(exit_code(&*not_found, 1), 1);
        let timed_out: Box<dyn Error> = Box::new(std::io::Error::new(std::io::ErrorKind::TimedOut, "the disk did not answer"));
        assert_eq!(exit_code(&*timed_out, 2), 2);
    }
}
