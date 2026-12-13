//! The tar view of Phase 49: the parts that make and read tar bytes.
//!
//! [`canon`] is the canonical tar writer, version 1 (D-3 of Phase 49). It
//! makes the same bytes from the same list of entries, also across releases.
//!
//! [`tree`] walks a stored tree and gives the canonical tar bytes of it to a
//! sink: a stream of tar bytes, or (plan 49-17) a stored view.
//!
//! [`scan`] reads any ustar, GNU or pax archive block by block, for the
//! import of plan 49-18 (D-5 of Phase 49).

pub mod canon;
pub mod scan;
pub mod tree;
