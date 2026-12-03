//! The refs. Each one is an object that a conditional put changes.
//!
//! An ETag comes from the bytes, so the same value would have the same
//! version two times. The facade does not allow that. So each stored value
//! starts with bytes that no other write has.

use crate::error::{Call, failed, strange};
use crate::{S3World, blob};
use lab_facade::{ErrorKind, RefSpace, Result, StoreError, Version, names};
use std::sync::atomic::Ordering;

/// The bytes before the value: the id of the world and a number.
const MARK: usize = 24;
/// The most bytes of a value. A ref is small and is in RAM as a whole.
const MAX_REF: usize = 32 << 20;

impl RefSpace for S3World {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        let key = self.keys.reference(op, key)?;
        self.request(names::REQ_GET);
        let get = self.lane.client().get_object();
        let get = get.bucket(self.lane.bucket()).key(key);
        let got = self.lane.block_on(blob::in_time(op, async {
            let mut out = get.send().await.map_err(failed(op, Call::Read))?;
            let version = blob::version(op, Call::Read, out.e_tag())?;
            let mut value = Vec::new();
            while let Some(piece) = out.body.try_next().await.map_err(blob::cut(op))? {
                if value.len() + piece.len() > MARK + MAX_REF {
                    return Err(StoreError::with(ErrorKind::Corrupt, op, "a ref too large"));
                }
                value.extend_from_slice(&piece);
            }
            if out.content_length != Some(value.len() as i64) {
                return Err(strange(op, Call::Read, "the length is wrong"));
            }
            Ok((value, version))
        }));
        let (mut value, version) = match got {
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        if value.len() < MARK {
            return Err(StoreError::with(ErrorKind::Corrupt, op, "a ref too short"));
        }
        value.drain(..MARK);
        self.count_read(value.len());
        Ok(Some((value, version)))
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "cas";
        let key = self.keys.reference(op, key)?;
        if new.len() > MAX_REF {
            return Err(StoreError::with(
                ErrorKind::Unsupported,
                op,
                "too many bytes for a ref",
            ));
        }
        let number = self.ref_writes.fetch_add(1, Ordering::Relaxed);
        let mut value = Vec::with_capacity(MARK + new.len());
        value.extend_from_slice(&self.world_id);
        value.extend_from_slice(&number.to_le_bytes());
        value.extend_from_slice(new);
        let put = self.lane.client().put_object();
        let put = match expected {
            None => put.if_none_match("*"),
            Some(v) => put.if_match(blob::etag(op, v)?),
        };
        let put = put.bucket(self.lane.bucket()).key(key).body(value.into());
        self.request(names::REQ_CAS);
        let out = self
            .lane
            .block_on(put.send())
            .map_err(failed(op, Call::Swap))?;
        self.count_written(new.len());
        blob::version(op, Call::Swap, out.e_tag())
    }

    /// Does nothing: a ref is durable when its call returns.
    fn sync(&self) -> Result<()> {
        self.meter.add(names::SYNCS, 1);
        Ok(())
    }
}
