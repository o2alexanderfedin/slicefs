//! The value of the head ref, in bytes (numbers are little endian). After the
//! header of `format`: epoch u64, the number of covers u32 and the covers (log
//! u64, position u64, epoch u64, the number of markers u32 and the markers,
//! which are two u64 each), flag u8 (1: a head follows), then number u64, flag
//! u8 (1: a root follows), root 33 B, and the payload to the end.

use crate::format::{Stored, unwrap, wrap};
use lab_facade::{HeadRecord, ObjId};

/// What the head covers of one log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cover {
    /// The name of the log.
    pub log: u64,
    /// Every record below this position is covered.
    pub pos: u64,
    /// The epoch that wrote this cover.
    pub epoch: u64,
    /// The last markers of the log that can be dropped by now: the epoch and
    /// the position.
    pub markers: Vec<(u64, u64)>,
}

/// The most markers of one cover.
const MARKERS: usize = 16;

impl Cover {
    /// Adds markers. They stay in the order of the epochs.
    pub fn add_markers(&mut self, more: &[(u64, u64)]) {
        self.markers.extend(more);
        self.markers.sort();
        self.markers.dedup();
        let old = self.markers.len().saturating_sub(MARKERS);
        self.markers.drain(..old);
    }

    /// True when a marker of a newer epoch comes before this position.
    pub fn fences(&self, epoch: u64, at: u64) -> bool {
        self.markers.iter().any(|(e, pos)| *e > epoch && *pos < at)
    }
}

/// The most covers. A host makes one, and one more after some crashes.
const COVERS: usize = 64;

/// The value of the head ref.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct HeadValue {
    pub epoch: u64,
    /// One for each log.
    pub covers: Vec<Cover>,
    /// `None` before the first commit.
    pub record: Option<HeadRecord>,
}

impl HeadValue {
    /// The cover of a log. A log that the head does not know has none.
    pub fn cover(&self, log: u64) -> Cover {
        let found = self.covers.iter().find(|c| c.log == log);
        found.cloned().unwrap_or(Cover {
            log,
            ..Cover::default()
        })
    }

    /// Sets the cover of one log. The covers of the other logs stay.
    pub fn set_cover(&mut self, cover: Cover) {
        self.covers.retain(|c| c.log != cover.log);
        self.covers.push(cover);
        let old = self.covers.len().saturating_sub(COVERS);
        self.covers.drain(..old);
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.epoch.to_le_bytes());
        out.extend_from_slice(&(self.covers.len() as u32).to_le_bytes());
        for c in &self.covers {
            for n in [c.log, c.pos, c.epoch] {
                out.extend_from_slice(&n.to_le_bytes());
            }
            out.extend_from_slice(&(c.markers.len() as u32).to_le_bytes());
            for n in c.markers.iter().flat_map(|(e, pos)| [*e, *pos]) {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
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
        let mut covers = Vec::new();
        for _ in 0..u32::from_le_bytes(take(&mut data)?) {
            let mut n = || take(&mut data).map(u64::from_le_bytes);
            let (log, pos, epoch) = (n()?, n()?, n()?);
            let mut markers = Vec::new();
            for _ in 0..u32::from_le_bytes(take(&mut data)?) {
                let mut n = || take(&mut data).map(u64::from_le_bytes);
                markers.push((n()?, n()?));
            }
            covers.push(Cover {
                log,
                pos,
                epoch,
                markers,
            });
        }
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
            covers,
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
            let mut v = HeadValue {
                epoch: 3,
                covers: Vec::new(),
                record,
            };
            for (log, pos) in [(5, 9), (6, 1), (5, 10)] {
                let mut cover = Cover {
                    log,
                    pos,
                    epoch: 3,
                    markers: Vec::new(),
                };
                cover.add_markers(&[(7, pos), (3, pos)]);
                assert!(cover.fences(6, pos + 1) && !cover.fences(6, pos));
                assert!(!cover.fences(7, pos + 1));
                v.set_cover(cover);
            }
            assert_eq!([5, 6, 7].map(|log| v.cover(log).pos), [10, 1, 0]);
            assert_eq!(HeadValue::decode(&v.encode()), Some(v));
        }
        assert_eq!(HeadValue::decode(b"short"), None);
    }
}
