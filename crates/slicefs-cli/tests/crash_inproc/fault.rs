//! The fault hook of host A: a `Backend` that wraps `DirBackend` (D-01).
//!
//! The hook comes in only through `AppBuilder::backend`. It counts the calls
//! of host A that change the shared store (`SharedPacks::write`,
//! `write_shared`, `remove`; `Values::swap`, `remove`, `remove_if`). Reads and
//! lists do not count: a background reader would make the count change from
//! run to run.
//!
//! After the stop fired, each call of host A halts, reads too. The halt is a
//! loop of sleeps of `poll` on the shared `ManualClock`, so the clock sees a
//! halted thread as a thread in a clock wait and can move on. The halt comes
//! before the call reaches the inner object, so a halted thread holds no lock
//! of the shared directory. A halted host gives nothing back (no lease, no
//! close), as a crashed process. At the release, each halted call and each
//! later call fails at once with an I/O error.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use slicefs::{Backend, DirBackend, Location, Parts};
use storage::{ErrorKind, Listed, PackName, SharedPacks, Space, StoreError, Values, Version};
use storage_engine::{Clock, ManualClock};

/// The fault state of one host. All the stores that the host opens share it.
pub struct HostFault {
    clock: Arc<ManualClock>,
    /// The length of one clock sleep of a halted thread.
    poll: Duration,
    /// The count of the calls that change the store, before the stop.
    visits: AtomicU64,
    /// The label of the stop, once it fired.
    fired: OnceLock<String>,
    /// The count of the threads that are halted now.
    parked: AtomicUsize,
    /// The labels (`<thread name>:<call>:<Space>`) of the halted calls, in
    /// the order they halted.
    halted: Mutex<Vec<String>>,
    /// Set at the end of the round: each halted call returns an error.
    released: AtomicBool,
}

impl HostFault {
    pub fn new(clock: Arc<ManualClock>, poll: Duration) -> Arc<HostFault> {
        Arc::new(HostFault {
            clock,
            poll,
            visits: AtomicU64::new(0),
            fired: OnceLock::new(),
            parked: AtomicUsize::new(0),
            halted: Mutex::new(Vec::new()),
            released: AtomicBool::new(false),
        })
    }

    /// Stop the host now (the after-op stop): each later call halts.
    pub fn fire(&self, label: &str) {
        let _ = self.fired.set(label.to_string());
    }

    /// The label of the stop, if it fired.
    pub fn label(&self) -> Option<&str> {
        self.fired.get().map(String::as_str)
    }

    /// The count of the calls that changed the store before the stop.
    pub fn visits(&self) -> u64 {
        self.visits.load(Ordering::SeqCst)
    }

    /// The count of the threads that are halted now.
    pub fn parked(&self) -> usize {
        self.parked.load(Ordering::SeqCst)
    }

    /// The labels of the calls that halted, in order.
    pub fn halted(&self) -> Vec<String> {
        self.halted.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// End the halt: each halted call and each later call fails at once.
    /// The caller then moves the clock, so each halted thread wakes.
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }

    pub fn is_released(&self) -> bool {
        self.released.load(Ordering::SeqCst)
    }

    /// Before a call that changes the store.
    fn before_change(&self, call: &'static str, space: Option<Space>) -> storage::Result<()> {
        if self.fired.get().is_none() {
            self.visits.fetch_add(1, Ordering::SeqCst);
        }
        self.before_any(call, space)
    }

    /// Before each call: a stopped host halts here, before the inner object.
    fn before_any(&self, call: &'static str, space: Option<Space>) -> storage::Result<()> {
        if self.fired.get().is_none() {
            return Ok(());
        }
        if !self.is_released() {
            let me = std::thread::current();
            let place = space.map_or_else(|| "Pack".to_string(), |s| format!("{s:?}"));
            let label = format!("{}:{call}:{place}", me.name().unwrap_or("unnamed"));
            self.halted.lock().unwrap_or_else(PoisonError::into_inner).push(label);
            self.parked.fetch_add(1, Ordering::SeqCst);
            while !self.is_released() {
                self.clock.sleep(self.poll);
            }
            self.parked.fetch_sub(1, Ordering::SeqCst);
        }
        Err(StoreError::with(ErrorKind::Io, call, "host crashed"))
    }
}

/// The `Backend` of host A: `DirBackend` with the fault hook on the packs
/// and the values that it gives.
pub struct FaultBackend {
    fault: Arc<HostFault>,
}

impl FaultBackend {
    pub fn new(fault: Arc<HostFault>) -> FaultBackend {
        FaultBackend { fault }
    }
}

impl Backend for FaultBackend {
    fn scheme(&self) -> &str {
        DirBackend.scheme()
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        DirBackend.home_key(at)
    }

    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts> {
        let inner = DirBackend.connect(at, home)?;
        Ok(Parts {
            packs: Arc::new(FaultPacks { inner: inner.packs, fault: Arc::clone(&self.fault) }),
            values: Arc::new(FaultValues { inner: inner.values, fault: Arc::clone(&self.fault) }),
            scratch: inner.scratch,
        })
    }
}

struct FaultPacks {
    inner: Arc<dyn SharedPacks>,
    fault: Arc<HostFault>,
}

impl SharedPacks for FaultPacks {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }

    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.fault.before_change("packs.write", None)?;
        self.inner.write(name, data)
    }

    fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.fault.before_change("packs.write_shared", None)?;
        self.inner.write_shared(name, data)
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.fault.before_any("packs.read", None)?;
        self.inner.read(name, off, buf)
    }

    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.fault.before_change("packs.remove", None)?;
        self.inner.remove(names)
    }

    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.fault.before_any("packs.each", None)?;
        self.inner.each(f)
    }
}

struct FaultValues {
    inner: Arc<dyn Values>,
    fault: Arc<HostFault>,
}

impl Values for FaultValues {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, Version)>> {
        self.fault.before_any("values.get", Some(space))?;
        self.inner.get(space, key)
    }

    fn swap(&self, space: Space, key: &str, expected: Option<&Version>, new: &[u8]) -> storage::Result<Version> {
        self.fault.before_change("values.swap", Some(space))?;
        self.inner.swap(space, key, expected, new)
    }

    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        self.fault.before_change("values.remove", Some(space))?;
        self.inner.remove(space, key)
    }

    fn remove_if(&self, space: Space, key: &str, version: &Version) -> storage::Result<()> {
        self.fault.before_change("values.remove_if", Some(space))?;
        self.inner.remove_if(space, key, version)
    }

    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.fault.before_any("values.list", Some(space))?;
        self.inner.list(space, prefix, after, limit)
    }
}
