//! Two devices in memory, for conformance tests and byte counters:
//! [`DeviceMock`] has the form of NVMe 2.0 computational storage, and
//! [`KvLowerMock`] has the limits of a stock NVMe KV device.
//!
//! They are mocks. They have no timing model, and they are not a backend.
//! The facts of the specification that they follow (volatile device memory,
//! range sets, activation, no order of commands, 16 byte keys, a list with
//! no fixed order) come from the research notes. They were not checked again
//! against the specification text; DEC-02 does that.
//!
//! The module `programs` holds the mock's own code of the programs. It
//! shares no function with another candidate of the lab.

pub mod kv;
pub mod nvme;
mod programs;

pub use kv::{KV_INFO, KvLowerMock};
pub use nvme::{DEVICE_INFO, DeviceMock};

use lab_facade::{ErrorKind, StoreError};
use std::ops::Range;

/// Something over a limit of `info()`.
fn over_limit(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Unsupported, op, "over a limit of the device")
}

/// An address that does not exist.
fn bad_address(op: &'static str) -> StoreError {
    StoreError::with(ErrorKind::Io, op, "outside the device")
}

/// The range, when all of it is below `total`.
fn span(off: u64, len: u64, total: usize) -> Option<Range<usize>> {
    let end = off.checked_add(len).filter(|e| *e <= total as u64)?;
    Some(off as usize..end as usize)
}
