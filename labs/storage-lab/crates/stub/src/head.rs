//! The value of the head ref, in bytes (numbers are little endian). After the
//! header of `format`: epoch u64, covered u64, flag u8 (1: a head follows), then number u64, flag u8
//! (1: a root follows), root 33 B, and the payload to the end.

use crate::format::{Stored, unwrap, wrap};
use lab_facade::{HeadRecord, ObjId};

/// The value of the head ref.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeadValue {
    pub epoch: u64,
    /// Every log record below this position is covered by the head.
    pub covered: u64,
    /// `None` before the first commit.
    pub record: Option<HeadRecord>,
}

impl HeadValue {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&self.covered.to_le_bytes());
        let Some(r) = &self.record else {
            out.push(0);
            return wrap(&out);
        };
        out.push(1);
        out.extend_from_slice(&r.number.to_le_bytes());
        match &r.root {
            None => out.push(0),
            Some(id) => {
                out.push(1);
                out.extend_from_slice(&id.0);
            }
        }
        out.extend_from_slice(&r.payload);
        wrap(&out)
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let Stored::Good(mut data) = unwrap(data) else {
            return None;
        };
        fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
            let (now, later) = data.split_first_chunk::<N>()?;
            *data = later;
            Some(*now)
        }
        let epoch = u64::from_le_bytes(take(&mut data)?);
        let covered = u64::from_le_bytes(take(&mut data)?);
        let record = match take::<1>(&mut data)? {
            [0] if data.is_empty() => None,
            [1] => Some(HeadRecord {
                number: u64::from_le_bytes(take(&mut data)?),
                root: match take::<1>(&mut data)? {
                    [0] => None,
                    [1] => Some(ObjId(take(&mut data)?)),
                    _ => return None,
                },
                payload: data.to_vec(),
            }),
            _ => return None,
        };
        Some(HeadValue {
            epoch,
            covered,
            record,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_value_round_trips() {
        let with = |root, payload: &[u8]| {
            Some(HeadRecord {
                number: 7,
                root,
                payload: payload.to_vec(),
            })
        };
        for record in [
            None,
            with(None, b""),
            with(Some(ObjId::of(b"x")), b"payload"),
        ] {
            let v = HeadValue {
                epoch: 3,
                covered: 9,
                record,
            };
            assert_eq!(HeadValue::decode(&v.encode()), Some(v));
        }
        assert_eq!(HeadValue::decode(b"short"), None);
    }
}
