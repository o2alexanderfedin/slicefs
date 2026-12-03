//! A world in memory with a crash. This first form has blobs (with no
//! uploads), refs and a log. It injects no fault but the crash.
//!
//! Each value has its current and its durable state. Under `DirtyWindow` a
//! sync copies the one to the other; under `AckDurable` a blob or ref change
//! is durable at once. The log is always `DirtyWindow`. A removal is durable
//! at once. `crash()` goes back to the durable state. Version numbers and
//! the step counter never go back.

use lab_facade::{
    BlobLimits, BlobSpace, CrashModel, Device, ErrorKind, Fault, FaultRule, Faults, KvSpace,
    LocalSpace, Location, LogSpace, Lsn, Meter, Page, PutCond, RefSpace, Result, RuleId, Space,
    StoreError, UploadId, Version, World, WorldSpec, names,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;
use std::sync::{Arc, Mutex, MutexGuard};

/// A stored value.
#[derive(Clone)]
struct Value {
    data: Arc<Vec<u8>>,
    version: u64,
}

type Values = BTreeMap<String, Value>;

#[derive(Default)]
struct State {
    blobs: Values,
    blobs_durable: Values,
    /// The blobs that changed since the last sync.
    blobs_dirty: BTreeSet<String>,
    refs: Values,
    refs_durable: Values,
    /// Every record of the log.
    log: BTreeMap<u64, Arc<Vec<u8>>>,
    /// The position of the next record.
    log_next: u64,
    /// Every record below this position is durable.
    log_durable: u64,
    last_version: u64,
    ops: BTreeMap<(Space, &'static str), u64>,
    steps: u64,
    crash_at: Option<u64>,
    crashed: bool,
}

impl State {
    fn new_version(&mut self) -> u64 {
        self.last_version += 1;
        self.last_version
    }
}

/// The world.
pub struct FaultWorld {
    spec: WorldSpec,
    state: Mutex<State>,
    meter: Meter,
    device: Option<Arc<dyn Device>>,
    kv: Option<Arc<dyn KvSpace>>,
}

fn version(n: u64) -> Version {
    Version(n.to_le_bytes().to_vec())
}

fn unsupported<T>(op: &'static str) -> Result<T> {
    Err(StoreError::new(ErrorKind::Unsupported, op))
}

impl FaultWorld {
    /// A new empty world. `crash()` takes the power from the device and the
    /// key-value store when they are given.
    ///
    /// # Panics
    ///
    /// With `payload_on_disk`, which this form does not have.
    pub fn new(
        spec: WorldSpec,
        device: Option<Arc<dyn Device>>,
        kv: Option<Arc<dyn KvSpace>>,
    ) -> Arc<FaultWorld> {
        assert!(
            !spec.payload_on_disk,
            "payload_on_disk is not there yet (plan 02 of Phase 38 adds it)"
        );
        Arc::new(FaultWorld {
            spec,
            state: Mutex::default(),
            meter: Meter::default(),
            device,
            kv,
        })
    }

    /// A call that changes nothing.
    fn look(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.state.lock().unwrap();
        if s.crashed {
            return Err(StoreError::new(ErrorKind::Crashed, op));
        }
        *s.ops.entry((space, op)).or_default() += 1;
        Ok(s)
    }

    /// A call that changes something: one step.
    fn step(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.look(space, op)?;
        if s.crash_at == Some(s.steps) {
            s.crashed = true;
            return Err(StoreError::new(ErrorKind::Crashed, op));
        }
        s.steps += 1;
        Ok(s)
    }

    fn at_once(&self) -> bool {
        self.spec.model == CrashModel::AckDurable
    }

    fn wrote(&self, n: usize) {
        self.meter.add(names::WRITE_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }

    fn read(&self, n: usize) {
        self.meter.add(names::READ_BYTES, n as u64);
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }
}

impl World for FaultWorld {
    fn location(&self) -> Location {
        Location::Memory
    }

    fn crash_model(&self, s: Space) -> CrashModel {
        match s {
            Space::Blob | Space::Ref => self.spec.model,
            Space::Log | Space::Local | Space::Device | Space::Kv => CrashModel::DirtyWindow,
        }
    }

    fn blobs(&self) -> Option<&dyn BlobSpace> {
        Some(self)
    }

    fn refs(&self) -> Option<&dyn RefSpace> {
        Some(self)
    }

    fn log(&self) -> Option<&dyn LogSpace> {
        Some(self)
    }

    fn local(&self) -> Option<&dyn LocalSpace> {
        None
    }

    fn device(&self) -> Option<&dyn Device> {
        self.device.as_deref()
    }

    fn kv(&self) -> Option<&dyn KvSpace> {
        self.kv.as_deref()
    }

    fn faults(&self) -> Option<&dyn Faults> {
        Some(self)
    }

    fn meter(&self) -> &Meter {
        &self.meter
    }

    fn crash(&self) {
        let mut s = self.state.lock().unwrap();
        s.blobs = s.blobs_durable.clone();
        s.blobs_dirty.clear();
        s.refs = s.refs_durable.clone();
        let end = s.log_durable;
        s.log.split_off(&end);
        s.log_next = end;
        s.crash_at = None;
        s.crashed = false;
        if let Some(d) = &self.device {
            d.power_loss();
        }
        if let Some(k) = &self.kv {
            k.power_loss();
        }
    }
}

impl BlobSpace for FaultWorld {
    fn limits(&self) -> BlobLimits {
        BlobLimits {
            max_put_bytes: 5 << 30,
            min_part_bytes: 5 << 20,
            max_parts: 10_000,
            list_page: 1000,
        }
    }

    fn put(&self, key: &str, data: &[u8], cond: PutCond<'_>) -> Result<Version> {
        let mut s = self.step(Space::Blob, "put")?;
        let (name, conflict) = match cond {
            PutCond::Always => (names::REQ_PUT, None),
            PutCond::IfAbsent => (
                names::REQ_CAS,
                s.blobs.get(key).map(|_| ErrorKind::AlreadyExists),
            ),
            PutCond::IfMatch(v) => (
                names::REQ_CAS,
                match s.blobs.get(key) {
                    Some(b) if version(b.version) == *v => None,
                    _ => Some(ErrorKind::CasConflict),
                },
            ),
        };
        self.meter.add(name, 1);
        if let Some(kind) = conflict {
            return Err(StoreError::new(kind, "blob.put"));
        }
        self.wrote(data.len());
        let v = s.new_version();
        let value = Value {
            data: Arc::new(data.to_vec()),
            version: v,
        };
        if self.at_once() {
            s.blobs_durable.insert(key.to_string(), value.clone());
        } else {
            s.blobs_dirty.insert(key.to_string());
        }
        s.blobs.insert(key.to_string(), value);
        Ok(version(v))
    }

    fn head(&self, key: &str) -> Result<Option<(u64, Version)>> {
        let s = self.look(Space::Blob, "head")?;
        self.meter.add(names::REQ_HEAD, 1);
        Ok(s.blobs
            .get(key)
            .map(|b| (b.data.len() as u64, version(b.version))))
    }

    fn get_range(&self, key: &str, off: u64, buf: &mut [u8]) -> Result<usize> {
        let s = self.look(Space::Blob, "get_range")?;
        self.meter.add(names::REQ_GET, 1);
        let Some(b) = s.blobs.get(key) else {
            return Err(StoreError::new(ErrorKind::NotFound, "blob.get_range"));
        };
        let rest = b.data.get(off as usize..).unwrap_or(&[]);
        let n = rest.len().min(buf.len());
        buf[..n].copy_from_slice(&rest[..n]);
        self.read(n);
        Ok(n)
    }

    fn delete(&self, keys: &[&str]) -> Result<()> {
        let mut s = self.step(Space::Blob, "delete")?;
        self.meter.add(names::REQ_DELETE, 1);
        for k in keys {
            s.blobs.remove(*k);
            s.blobs_durable.remove(*k);
        }
        Ok(())
    }

    fn list(
        &self,
        prefix: &str,
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<Page<(String, u64)>> {
        let s = self.look(Space::Blob, "list")?;
        self.meter.add(names::REQ_LIST, 1);
        let limit = limit.clamp(1, self.limits().list_page);
        // The token is the last name of the page before.
        let start = match after.map(String::from_utf8_lossy) {
            Some(t) if t.as_ref() >= prefix => Bound::Excluded(t.into_owned()),
            _ => Bound::Included(prefix.to_string()),
        };
        let mut found = s
            .blobs
            .range((start, Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(prefix));
        let items: Vec<(String, u64)> = found
            .by_ref()
            .take(limit)
            .map(|(k, b)| (k.clone(), b.data.len() as u64))
            .collect();
        let next = match (found.next(), items.last()) {
            (Some(_), Some((k, _))) => Some(k.clone().into_bytes()),
            _ => None,
        };
        Ok(Page { items, next })
    }

    fn upload_begin(&self, _key: &str) -> Result<UploadId> {
        unsupported("blob.upload_begin")
    }

    fn upload_part(&self, _u: &UploadId, _number: u32, _data: &[u8]) -> Result<Version> {
        unsupported("blob.upload_part")
    }

    fn upload_copy_part(
        &self,
        _u: &UploadId,
        _number: u32,
        _src: &str,
        _off: u64,
        _len: u64,
    ) -> Result<Version> {
        unsupported("blob.upload_copy_part")
    }

    fn upload_complete(
        &self,
        _u: &UploadId,
        _parts: &[(u32, Version)],
        _cond: PutCond<'_>,
    ) -> Result<Version> {
        unsupported("blob.upload_complete")
    }

    fn upload_abort(&self, _u: &UploadId) -> Result<()> {
        unsupported("blob.upload_abort")
    }

    fn uploads(&self, _after: Option<&[u8]>, _limit: usize) -> Result<Page<(String, UploadId)>> {
        unsupported("blob.uploads")
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.step(Space::Blob, "sync")?;
        self.meter.add(names::SYNCS, 1);
        for k in std::mem::take(&mut s.blobs_dirty) {
            if let Some(b) = s.blobs.get(&k).cloned() {
                s.blobs_durable.insert(k, b);
            }
        }
        Ok(())
    }
}

impl RefSpace for FaultWorld {
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        let s = self.look(Space::Ref, "get")?;
        self.meter.add(names::REQ_GET, 1);
        let Some(r) = s.refs.get(key) else {
            return Ok(None);
        };
        self.read(r.data.len());
        Ok(Some((r.data.to_vec(), version(r.version))))
    }

    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version> {
        let mut s = self.step(Space::Ref, "cas")?;
        self.meter.add(names::REQ_CAS, 1);
        if s.refs.get(key).map(|r| version(r.version)).as_ref() != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, "ref.cas"));
        }
        self.wrote(new.len());
        let v = s.new_version();
        let value = Value {
            data: Arc::new(new.to_vec()),
            version: v,
        };
        if self.at_once() {
            s.refs_durable.insert(key.to_string(), value.clone());
        }
        s.refs.insert(key.to_string(), value);
        Ok(version(v))
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.step(Space::Ref, "sync")?;
        self.meter.add(names::SYNCS, 1);
        s.refs_durable = s.refs.clone();
        Ok(())
    }
}

impl LogSpace for FaultWorld {
    fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let mut s = self.step(Space::Log, "append")?;
        self.wrote(rec.len());
        let at = s.log_next;
        s.log.insert(at, Arc::new(rec.to_vec()));
        s.log_next += 1;
        Ok(Lsn(at))
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.step(Space::Log, "sync")?;
        self.meter.add(names::SYNCS, 1);
        s.log_durable = s.log_next;
        Ok(())
    }

    fn read(&self, from: Lsn, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()> {
        let mut from = from.0;
        loop {
            // `f` runs with no lock, so it may call the world.
            let (at, rec) = {
                let s = self.look(Space::Log, "read")?;
                match s.log.range(from..).next() {
                    Some((at, rec)) => (*at, rec.clone()),
                    None => return Ok(()),
                }
            };
            self.read(rec.len());
            if !f(Lsn(at), &rec)? {
                return Ok(());
            }
            from = at + 1;
        }
    }

    fn drop_before(&self, l: Lsn) -> Result<()> {
        let mut s = self.step(Space::Log, "drop_before")?;
        s.log = s.log.split_off(&l.0);
        s.log_next = s.log_next.max(l.0);
        s.log_durable = s.log_durable.max(l.0);
        Ok(())
    }
}

impl Faults for FaultWorld {
    fn supports(&self, _space: Space, _fault: Fault) -> bool {
        false
    }

    fn inject(&self, _rule: FaultRule) -> Result<RuleId> {
        unsupported("faults.inject")
    }

    fn fired(&self, _rule: RuleId) -> u64 {
        0
    }

    fn ops_seen(&self) -> Vec<(Space, &'static str, u64)> {
        let s = self.state.lock().unwrap();
        s.ops.iter().map(|((sp, op), n)| (*sp, *op, *n)).collect()
    }

    fn clear(&self) {}

    fn steps(&self) -> u64 {
        self.state.lock().unwrap().steps
    }

    fn crash_at_step(&self, step: Option<u64>) {
        self.state.lock().unwrap().crash_at = step;
    }

    fn hold(&self, _space: Space, _op: &'static str, _on: bool) -> Result<()> {
        unsupported("faults.hold")
    }

    fn parked(&self, _space: Space, _op: &'static str) -> usize {
        0
    }

    fn set_space_left(&self, _bytes: Option<u64>) -> Result<()> {
        unsupported("faults.set_space_left")
    }

    fn set_list_page(&self, _items: usize) -> Result<()> {
        unsupported("faults.set_list_page")
    }

    fn damage(&self, _space: Space, _name: &str, _off: u64) -> Result<()> {
        unsupported("faults.damage")
    }

    fn names(&self, space: Space) -> Vec<String> {
        let s = self.state.lock().unwrap();
        match space {
            Space::Blob => s.blobs.keys().cloned().collect(),
            Space::Ref => s.refs.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }
}
