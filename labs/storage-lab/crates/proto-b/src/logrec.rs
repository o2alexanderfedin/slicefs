//! The form of a log record: the length of the data, the epoch, a hash of the
//! data, a hash of these three, then the data.
//!
//! A crash can leave a first part of the last record. Then the record is
//! shorter than its head says, or shorter than a head. That is certain,
//! because the head has a hash. Every other difference is Corrupt.

use lab_facade::{ErrorKind, Result, StoreError};

const HASH: usize = 16;
/// The bytes of the head that its hash covers.
const COVERED: usize = 8 + HASH;
const HEAD: usize = COVERED + HASH;

/// What is in the log.
pub enum Record<'a> {
    /// The epoch of the writer, and the data.
    Whole(u32, &'a [u8]),
    /// Only a first part of a record that had no sync.
    Cut,
}

fn sum(data: &[u8]) -> [u8; HASH] {
    let mut h = [0; HASH];
    h.copy_from_slice(&blake3::hash(data).as_bytes()[..HASH]);
    h
}

/// The bytes of a record.
pub fn encode(epoch: u64, data: &[u8]) -> Result<Vec<u8>> {
    let Ok(len) = u32::try_from(data.len()) else {
        return Err(StoreError::with(
            ErrorKind::Unsupported,
            "log_append",
            "the record is too long",
        ));
    };
    let mut r = Vec::with_capacity(HEAD + data.len());
    r.extend(len.to_le_bytes());
    r.extend((epoch as u32).to_le_bytes());
    r.extend(sum(data));
    r.extend(sum(&r));
    r.extend(data);
    Ok(r)
}

/// The record of the bytes.
pub fn decode(rec: &[u8]) -> Result<Record<'_>> {
    let corrupt = || StoreError::new(ErrorKind::Corrupt, "log record");
    let Some((head, data)) = rec.split_at_checked(HEAD) else {
        return Ok(Record::Cut);
    };
    if sum(&head[..COVERED]) != head[COVERED..] {
        return Err(corrupt());
    }
    let n = |at: usize| u32::from_le_bytes(std::array::from_fn(|k| head[at + k]));
    let len = n(0) as usize;
    if data.len() < len {
        return Ok(Record::Cut);
    }
    if data.len() > len || sum(data) != head[8..COVERED] {
        return Err(corrupt());
    }
    Ok(Record::Whole(n(4), data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_is_never_corrupt_and_a_wrong_byte_is_never_a_cut() {
        for data in [&b""[..], b"x", b"some data"] {
            let r = encode(3, data).unwrap();
            assert!(matches!(decode(&r), Ok(Record::Whole(3, d)) if d == data));
            for cut in 0..r.len() {
                assert!(matches!(decode(&r[..cut]), Ok(Record::Cut)));
            }
            for at in 0..r.len() {
                let mut wrong = r.clone();
                wrong[at] ^= 0xff;
                assert!(decode(&wrong).is_err());
            }
        }
    }
}
