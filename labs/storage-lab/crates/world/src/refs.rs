//! The ref space. A ref is never torn: it changes as a whole.

use crate::faults::Cond;
use crate::{FaultWorld, Value, version};
use lab_facade::{ErrorKind, Fault, RefSpace, Result, Space, StoreError, Version, names};
use std::sync::Arc;

impl RefSpace for FaultWorld {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let op = "get";
        let mut s = self.look(Space::Ref, op)?;
        self.meter.add(names::REQ_GET, 1);
        s.fail(Space::Ref, op, Cond::None)?;
        let Some(r) = s.refs.get(key) else {
            return Ok(None);
        };
        let v = version(r.version);
        let mut data = s.payload.read_small(&r.data)?;
        s.corrupt(Space::Ref, op, &mut data);
        self.read(data.len());
        Ok(Some((data, v)))
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let op = "cas";
        let mut s = self.step(Space::Ref, op)?;
        self.meter.add(names::REQ_CAS, 1);
        let cond = match expected {
            None => Cond::Free,
            Some(_) => Cond::Match,
        };
        s.fail(Space::Ref, op, cond)?;
        if s.refs.get(key).map(|r| version(r.version)).as_ref() != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, op));
        }
        s.grow(op, new.len() as u64)?;
        let data = s.payload.keep(new)?;
        self.wrote(new.len());
        let v = s.new_version();
        let value = Value {
            data: Arc::new(data),
            version: v,
        };
        s.refs.set(key.to_string(), Some(value), self.at_once());
        s.lost(Space::Ref, op)?;
        Ok(version(v))
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.sync_step(Space::Ref, "sync")?;
        if s.take(Space::Ref, "sync", Fault::SyncFails) {
            s.refs.sync_failed();
            return Err(StoreError::new(ErrorKind::Io, "sync"));
        }
        s.refs.sync();
        Ok(())
    }
}
