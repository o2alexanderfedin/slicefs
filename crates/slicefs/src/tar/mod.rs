//! The tar view of Phase 49: the parts that make and read tar bytes.
//!
//! [`canon`] is the canonical tar writer, version 1 (D-3 of Phase 49). It
//! makes the same bytes from the same list of entries, also across releases.

pub mod canon;
