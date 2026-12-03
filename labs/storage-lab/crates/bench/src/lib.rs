//! The bench driver. It defines each workload once and runs it on any
//! candidate and any world through the facade.
//!
//! One process is one run. The report shows the counts first, then the CPU
//! time, then the wall time. The CSV has the columns and the metric names of
//! `scripts/baseline/tolerance.py`.
//!
//! The number of a smoke run has no meaning. It only proves the code path.

pub mod cli;
pub mod config;
mod counts;
pub mod crash_loop;
pub mod latency;
pub mod measure;
pub mod report;
mod scratch;
pub mod workloads;

use lab_facade::StoreError;
use std::fmt;

/// Why a run ended early.
#[derive(Debug)]
pub enum Failure {
    /// A call of the candidate or of the world failed.
    Store(StoreError),
    /// A check of the driver does not hold.
    Check(String),
    /// The arguments or the surroundings of the run are wrong.
    Usage(String),
}

impl From<StoreError> for Failure {
    fn from(e: StoreError) -> Self {
        Failure::Store(e)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Store(e) => write!(f, "{e}"),
            Failure::Check(why) => write!(f, "check: {why}"),
            Failure::Usage(why) => write!(f, "{why}"),
        }
    }
}

/// The result of a part of a run.
pub type Run<T> = std::result::Result<T, Failure>;

/// An I/O error of the driver itself, not of the candidate.
fn io(what: &str) -> impl Fn(std::io::Error) -> Failure + '_ {
    move |e| Failure::Usage(format!("{what}: {e}"))
}

/// Fails the run when the check does not hold.
fn check(holds: bool, why: impl FnOnce() -> String) -> Run<()> {
    if holds {
        Ok(())
    } else {
        Err(Failure::Check(why()))
    }
}
