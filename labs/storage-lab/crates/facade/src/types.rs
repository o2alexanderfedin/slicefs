//! Small types that all traits share.

use crate::error::Result;
use std::fmt;

/// The id of an object: the tag byte 0x1e, then the BLAKE3-256 digest of its
/// bytes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ObjId(pub [u8; 33]);

impl ObjId {
    /// The tag byte of a BLAKE3-256 id.
    pub const TAG: u8 = 0x1e;

    /// The id of these bytes.
    pub fn of(data: &[u8]) -> Self {
        let mut id = [Self::TAG; 33];
        id[1..].copy_from_slice(blake3::hash(data).as_bytes());
        ObjId(id)
    }
}

/// Lower-case hex, 66 digits.
impl fmt::Display for ObjId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

/// The version of a stored value. Opaque: only equality has a meaning.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Version(pub Vec<u8>);

/// The fencing number of a writer session.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Epoch(pub u64);

/// The position of a log record. Later records have higher numbers.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Lsn(pub u64);

/// One page of a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    /// The items. The list can be empty while `next` is set.
    pub items: Vec<T>,
    /// The opaque token of the next page, or `None` at the end.
    pub next: Option<Vec<u8>>,
}

/// Bytes of a known length that a stream write reads part by part.
pub trait Source {
    /// The length in bytes.
    fn len(&self) -> u64;
    /// Whether this source contains zero bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Fills `buf` from `off`. A range past the end is an error of kind Io.
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()>;
}
