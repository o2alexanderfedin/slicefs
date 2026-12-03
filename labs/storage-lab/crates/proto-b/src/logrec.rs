//! The form of a log record: the length of the data, the epoch, the kind, the
//! name of the log, what a barrier saved, a hash of the data, a hash of all
//! these, then the data.
//!
//! A crash can leave a first part of the last record. Then the record is
//! shorter than its head says, or shorter than a head. That is certain,
//! because the head has a hash. Every other difference is Corrupt.
//!
//! What a replay gives:
//!
//! - A Writer starts with a fence. A record of an older writer that comes
//!   after the fence came too late and never counts.
//! - A Writer that opens writes the records that no head covers again and
//!   syncs them, because a sync of the first ones can have failed. A head that
//!   names its epoch makes these copies count and the first ones not.

use crate::head::HeadValue;
use lab_facade::{ErrorKind, Result, StoreError};

const HASH: usize = 16;
/// The bytes of the head that its hash covers.
const COVERED: usize = 9 + 16 + 8 + HASH;
const HEAD: usize = COVERED + HASH;

/// The kind of a record.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Data,
    /// A writer opened.
    Fence,
    /// A record of an earlier session, written again.
    Copy,
    /// A sync failed, so records before this one can be lost.
    Lost,
}

/// A whole record.
pub struct Rec<'a> {
    pub epoch: u64,
    pub kind: Kind,
    /// The name of the log.
    pub log: [u8; 16],
    /// A range of packs of this epoch that a barrier saved before. So a
    /// shorter one is damaged, also when no head says so yet.
    pub synced: (u32, u32),
    pub data: &'a [u8],
}

fn sum(data: &[u8]) -> [u8; HASH] {
    let mut h = [0; HASH];
    h.copy_from_slice(&blake3::hash(data).as_bytes()[..HASH]);
    h
}

/// The bytes of a record.
pub fn encode(r: &Rec<'_>) -> Result<Vec<u8>> {
    let Ok(len) = u32::try_from(r.data.len()) else {
        return Err(StoreError::with(
            ErrorKind::Unsupported,
            "log_append",
            "the record is too long",
        ));
    };
    let mut b = Vec::with_capacity(HEAD + r.data.len());
    b.extend(len.to_le_bytes());
    b.extend((r.epoch as u32).to_le_bytes());
    b.push(r.kind as u8);
    b.extend(r.log);
    b.extend(r.synced.0.to_le_bytes());
    b.extend(r.synced.1.to_le_bytes());
    b.extend(sum(r.data));
    b.extend(sum(&b));
    b.extend(r.data);
    Ok(b)
}

/// The record of the bytes, or `None` for a first part of a record that had no
/// sync.
pub fn decode(rec: &[u8]) -> Result<Option<Rec<'_>>> {
    let corrupt = || StoreError::new(ErrorKind::Corrupt, "log record");
    let Some((head, data)) = rec.split_at_checked(HEAD) else {
        return Ok(None);
    };
    if sum(&head[..COVERED]) != head[COVERED..] {
        return Err(corrupt());
    }
    let n = |at: usize| u32::from_le_bytes(std::array::from_fn(|k| head[at + k]));
    let len = n(0) as usize;
    if data.len() < len {
        return Ok(None);
    }
    if data.len() > len || sum(data) != head[COVERED - HASH..COVERED] {
        return Err(corrupt());
    }
    Ok(Some(Rec {
        epoch: u64::from(n(4)),
        kind: match head[8] {
            0 => Kind::Data,
            1 => Kind::Fence,
            2 => Kind::Copy,
            3 => Kind::Lost,
            _ => return Err(corrupt()),
        },
        log: std::array::from_fn(|k| head[9 + k]),
        synced: (n(25), n(29)),
        data,
    }))
}

/// Picks the records that count. It must see each record from the start of
/// the log on.
#[derive(Default)]
pub struct Filter {
    newest: u64,
}

impl Filter {
    pub fn counts(&mut self, head: &HeadValue, at: u64, r: &Rec<'_>) -> bool {
        if r.epoch < self.newest {
            return false;
        }
        self.newest = r.epoch;
        let pos = head.log(&r.log);
        let after = at >= pos.from && r.epoch >= pos.epoch;
        match r.kind {
            Kind::Fence | Kind::Lost => false,
            Kind::Data => after,
            Kind::Copy => after && r.epoch == pos.epoch,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(epoch: u64, kind: Kind, data: &[u8]) -> Rec<'_> {
        Rec {
            epoch,
            kind,
            log: [7; 16],
            synced: (2, 9),
            data,
        }
    }

    #[test]
    fn a_cut_is_never_corrupt_and_a_wrong_byte_is_never_a_cut() {
        for data in [&b""[..], b"x", b"some data"] {
            let r = encode(&rec(3, Kind::Copy, data)).unwrap();
            let d = decode(&r).unwrap().unwrap();
            assert_eq!((d.epoch, d.kind, d.data), (3, Kind::Copy, data));
            assert_eq!((d.log, d.synced), ([7; 16], (2, 9)));
            for cut in 0..r.len() {
                assert!(decode(&r[..cut]).unwrap().is_none());
            }
            for at in 0..r.len() {
                let mut wrong = r.clone();
                wrong[at] ^= 0xff;
                assert!(decode(&wrong).is_err());
            }
        }
    }

    #[test]
    fn copies_count_only_with_their_head_and_late_records_never() {
        let log = [
            rec(1, Kind::Fence, b""),
            rec(1, Kind::Data, b"a"),
            rec(2, Kind::Fence, b""),
            rec(2, Kind::Copy, b"a"),
            rec(1, Kind::Data, b"late"),
            rec(2, Kind::Data, b"b"),
        ];
        let which = |head: &HeadValue| -> Vec<usize> {
            let mut f = Filter::default();
            let all = log.iter().enumerate();
            all.filter(|(at, r)| f.counts(head, *at as u64, r))
                .map(|(at, _)| at)
                .collect()
        };
        let mut head = HeadValue::default();
        assert_eq!(which(&head), [1, 5]);
        head.cover(&[7; 16], 2, 2);
        assert_eq!(which(&head), [3, 5]);
        head.cover(&[7; 16], 5, 2);
        assert_eq!(which(&head), [5]);
        head.cover(&[8; 16], 100, 9);
        assert_eq!(which(&head), [5], "the position of another log");
        // The fence was dropped, and then a record of the older writer came.
        let mut f = Filter::default();
        assert!(!f.counts(&head, 9, &rec(1, Kind::Data, b"late")));
        assert!(f.counts(&head, 10, &rec(2, Kind::Data, b"c")));
    }
}
