//! A world in memory, or with its payload in a temporary file, with a crash
//! and with faults.
//!
//! Each value has its current and its durable state. Under `DirtyWindow` a
//! sync copies the one to the other; under `AckDurable` a blob, upload or ref
//! change is durable at once. The log and the local files are always
//! `DirtyWindow`. A removal is durable at once. `crash()` goes back to the durable state. Versions and
//! the step counter never go back.
//!
//! A failed sync acts as on Linux: the changes that it did not save count as
//! clean. Reads still show them, but a crash loses them, also after a later
//! sync that works, unless they are written again. So with the fault
//! SyncFails the rule "after Ok every earlier change survives" of the facade
//! does not hold; that is the fault.
//!
//! A torn write under `DirtyWindow` tells the caller Ok. A crash before the
//! next good sync shows a prefix of the bytes. Under `AckDurable` a torn put
//! gives Transient and changes nothing: a put on S3 is whole or absent.

mod blob;
mod extents;
mod extra;
mod faults;
mod hold;
mod local;
mod log;
mod refs;
pub mod rss;
mod table;

use blob::Blobs;
use extents::{Extents, Payload};
use faults::{Cond, Rule};
use hold::Holds;
use lab_facade::{
    BlobSpace, CrashModel, Device, ErrorKind, Faults, KvSpace, LocalSpace, Location, LogSpace,
    Marks, MemMarks, Meter, RefSpace, Result, Rng, Space, StoreError, Version, World, WorldSpec,
    names,
};
use local::Local;
use log::Log;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use table::Table;

/// A stored value.
#[derive(Clone)]
struct Value {
    data: Arc<Extents>,
    version: u64,
}

struct State {
    payload: Payload,
    blobs: Blobs,
    refs: Table<String, Value>,
    log: Log,
    local: Local,
    last_version: u64,
    ops: BTreeMap<(Space, &'static str), u64>,
    steps: u64,
    crash_at: Option<u64>,
    crashed: bool,
    crashes: u64,
    holds: Holds,
    /// The bytes that writes may still add.
    space_left: Option<u64>,
    rules: Vec<Rule>,
    last_rule: u64,
    fired: BTreeMap<u64, u64>,
    list_page: Option<usize>,
    rng: Rng,
}

impl State {
    fn new_version(&mut self) -> u64 {
        self.last_version += 1;
        self.last_version
    }

    /// Takes space for a write, or gives NoSpace.
    fn grow(&mut self, op: &'static str, by: u64) -> Result<()> {
        if let Some(left) = &mut self.space_left {
            *left = left
                .checked_sub(by)
                .ok_or(StoreError::new(ErrorKind::NoSpace, op))?;
        }
        Ok(())
    }

    /// An error when the world has crashed.
    fn alive(&self, op: &'static str) -> Result<()> {
        if self.crashed {
            return Err(StoreError::new(ErrorKind::Crashed, op));
        }
        Ok(())
    }
}

/// The world.
pub struct FaultWorld {
    spec: WorldSpec,
    state: Mutex<State>,
    /// A hold changed.
    wake: Condvar,
    hold_max: Duration,
    meter: Meter,
    marks: MemMarks,
    device: Option<Arc<dyn Device>>,
    kv: Option<Arc<dyn KvSpace>>,
}

fn version(n: u64) -> Version {
    Version(n.to_le_bytes().to_vec())
}

impl FaultWorld {
    /// A new empty world. `crash()` takes the power from the device and the
    /// key-value store when they are given.
    ///
    /// # Panics
    ///
    /// With `payload_on_disk`, when the temporary file cannot be made.
    pub fn new(
        spec: WorldSpec,
        device: Option<Arc<dyn Device>>,
        kv: Option<Arc<dyn KvSpace>>,
    ) -> Arc<FaultWorld> {
        let state = State {
            payload: Payload::new(spec.payload_on_disk),
            blobs: Blobs::default(),
            refs: Table::default(),
            log: Log::default(),
            local: Local::default(),
            last_version: 0,
            ops: BTreeMap::new(),
            steps: 0,
            crash_at: None,
            crashed: false,
            crashes: 0,
            holds: Holds::default(),
            space_left: None,
            rules: Vec::new(),
            last_rule: 0,
            fired: BTreeMap::new(),
            list_page: None,
            rng: Rng::new(spec.seed),
        };
        Arc::new(FaultWorld {
            spec,
            state: Mutex::new(state),
            wake: Condvar::new(),
            hold_max: hold::HOLD_MAX,
            meter: Meter::default(),
            marks: MemMarks::default(),
            device,
            kv,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// The start of a call that changes nothing.
    fn look(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.state();
        s.alive(op)?;
        *s.ops.entry((space, op)).or_default() += 1;
        self.park(s, space, op)
    }

    /// The start of a call that changes something: one step.
    fn step(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.look(space, op)?;
        if s.crash_at == Some(s.steps) {
            s.crashed = true;
        }
        s.alive(op)?;
        s.steps += 1;
        Ok(s)
    }

    /// The start of a sync call: one step, with its faults but SyncFails.
    fn sync_step(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.step(space, op)?;
        self.meter.add(names::SYNCS, 1);
        s.fail(space, op, Cond::None)?;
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
        Some(self)
    }

    fn device(&self) -> Option<&dyn Device> {
        self.device.as_ref().map(|_| self as &dyn Device)
    }

    fn kv(&self) -> Option<&dyn KvSpace> {
        self.kv.as_ref().map(|_| self as &dyn KvSpace)
    }

    fn faults(&self) -> Option<&dyn Faults> {
        Some(self)
    }

    fn marks(&self) -> &dyn Marks {
        &self.marks
    }

    fn meter(&self) -> &Meter {
        &self.meter
    }

    fn crash(&self) {
        let mut s = self.state();
        s.blobs.crash();
        s.refs.crash();
        s.log.crash();
        s.local.crash();
        self.marks.clear();
        s.crashes += 1;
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
