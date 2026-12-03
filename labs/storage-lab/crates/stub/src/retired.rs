//! The objects that a GC is about to remove, in the ref `retired`.
//!
//! A GC first reads the version of each dead blob. Then it names the objects
//! in this ref, by compare and swap. Then it replaces each blob by a mark,
//! with the condition that the version is still the same.
//!
//! An open as Writer puts its epoch in the ref. After that an older session
//! cannot name more objects. The open writes the named blobs that are still
//! there again, so their versions change. So a removal of an older session
//! that comes late does nothing, also when it was already on its way.

use crate::format::{Stored, unwrap, wrap};
use lab_facade::{ObjId, Version};

/// The ref.
pub(crate) const RETIRED: &str = "retired";
/// The most objects of one swap.
pub(crate) const MOST: usize = 256;

/// The value of the ref.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RetiredValue {
    pub epoch: u64,
    /// The count of the swaps of this epoch.
    pub number: u64,
    pub ids: Vec<ObjId>,
}

impl RetiredValue {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.number.to_le_bytes());
        for id in &self.ids {
            out.extend_from_slice(&id.0);
        }
        wrap(&out)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let Stored::Good(data) = unwrap(data) else {
            return None;
        };
        let (epoch, data) = data.split_first_chunk::<8>()?;
        let (number, data) = data.split_first_chunk::<8>()?;
        let (ids, []) = data.as_chunks::<33>() else {
            return None;
        };
        Some(RetiredValue {
            epoch: u64::from_le_bytes(*epoch),
            number: u64::from_le_bytes(*number),
            ids: ids.iter().map(|id| ObjId(*id)).collect(),
        })
    }
}

/// What a session knows of the ref.
#[derive(Default)]
pub(crate) struct Retired {
    pub value: RetiredValue,
    pub version: Option<Version>,
}
