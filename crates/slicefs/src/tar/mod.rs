//! The tar view of Phase 49: the parts that make and read tar bytes.
//!
//! [`canon`] is the canonical tar writer, version 1 (D-3 of Phase 49). It
//! makes the same bytes from the same list of entries, also across releases.
//!
//! [`tree`] walks a stored tree and gives the canonical tar bytes of it to a
//! sink: a stream of tar bytes, or (plan 49-17) a stored view.
//!
//! [`view`] stores the canonical tar of a tree as an SFM1 manifest that a
//! commit object links (D-1 of Phase 49): the file data of the view is the
//! chunks of the files, so only the headers, the padding and the end blocks
//! are new bytes.
//!
//! [`scan`] reads any ustar, GNU or pax archive block by block, for the
//! import of plan 49-18 (D-5 of Phase 49).
//!
//! [`mount`] shows a stored view as one read-only `.tar` file of a mount of
//! a fixed commit (`slicefs mount --root REF --tar`, plan 49-19).

pub mod canon;
pub mod mount;
pub mod scan;
pub mod tree;
pub mod view;
