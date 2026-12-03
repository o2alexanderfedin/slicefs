//! The conformance suite: named properties that every candidate must have.
//! A property sees a candidate only through `Candidate` and `Session`.

mod root_after_objects;

use lab_facade::{Candidate, CrashModel, World};
use std::sync::Arc;

/// Where a property applies. The rule of the property says this, not the
/// design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// The fault world in memory.
    FaultWorld,
    /// A local file system.
    LocalFs,
    /// An S3 server.
    S3,
}

/// The result of a property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The candidate has the property.
    Pass,
    /// It does not, and why.
    Fail(String),
    /// The property did not run, and why. This is never a pass.
    NotRun(String),
}

/// How large a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    /// For each commit.
    Small,
    /// For a long run by hand.
    Full,
}

/// Makes a new empty world.
pub type WorldFactory = dyn Fn(CrashModel) -> Arc<dyn World> + Send + Sync;

/// What a property runs on.
pub struct Lab {
    /// The candidate.
    pub candidate: Box<dyn Candidate>,
    /// Makes a new empty world of the crash model. A world on real storage
    /// has its own model and does not use the argument.
    pub world: Box<WorldFactory>,
    /// The size of the run.
    pub scale: Scale,
}

/// One property.
pub struct Property {
    /// Its name.
    pub name: &'static str,
    /// Its rule.
    pub rule: &'static str,
    /// Where it applies.
    pub backends: &'static [Backend],
    /// Runs it.
    pub run: fn(&Lab) -> Outcome,
}

/// Every property.
pub fn all() -> Vec<Property> {
    vec![root_after_objects::PROPERTY]
}
