//! Design C: an engine of objects that takes batches and owns placement,
//! index and GC.
//!
//! ```text
//! session   the facade: epochs, commits, the log
//! engine    the contract of this design (ObjectEngine)
//! host      the engine on the host; gc, index, pack and offload are its parts
//! lower     packs, roots, journal and scratch over the spaces of a world
//! ```
//!
//! What is where:
//!
//! - The store: packs, the head, the list of doomed packs.
//! - This host, durable: the write log.
//! - This host, can be lost: index runs, live sets of a GC, pins. Nothing
//!   syncs them. With no local space they are temporary files.
//!
//! [`Exec::Auto`](lab_facade::Exec) is the host.

pub mod engine;
mod gc;
mod host;
mod index;
mod log;
pub mod lower;
mod offload;
mod pack;
mod pins;
mod root;
mod session;
mod syncs;

pub use host::Tuning;

use lab_facade::{Candidate, OpenMode, Result, Session, World};
use std::sync::Arc;

/// The candidate.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProtoC {
    /// The sizes that the engine works with.
    pub tuning: Tuning,
}

impl Candidate for ProtoC {
    fn name(&self) -> &'static str {
        "proto-c"
    }

    fn open(&self, world: &Arc<dyn World>, mode: OpenMode) -> Result<Arc<dyn Session>> {
        session::open(world, mode, self.tuning)
    }
}
