//! One runner for the three prototypes: candidate x world x property.
//!
//! - Every candidate has its default settings and gets the same worlds. After
//!   [`candidate`] made it, no code here knows which candidate it runs.
//! - A row is one (candidate, property, crash model). Each row runs in a
//!   process of its own. So the peak RSS that `bounded_memory` reads is the
//!   one of its row, and a panic or a hang stays in its row.
//! - The result is the outcome of the property, with no change. A row that
//!   did not run is NotRun, and NotRun is never a pass.

mod cell;
mod run;
mod worlds;

pub use cell::{Cell, run_cell};
pub use run::{Plan, Row, WRONG_CELL, run, table};
pub use worlds::Place;

use lab_facade::Candidate;

/// The candidates.
pub const CANDIDATES: [&str; 3] = ["proto-a", "proto-b", "proto-c"];

/// A candidate with its default settings.
pub fn candidate(name: &str) -> Option<Box<dyn Candidate>> {
    Some(match name {
        "proto-a" => Box::new(lab_proto_a::ProtoA::default()),
        "proto-b" => Box::new(lab_proto_b::ProtoB::default()),
        "proto-c" => Box::new(lab_proto_c::ProtoC::default()),
        _ => return None,
    })
}
