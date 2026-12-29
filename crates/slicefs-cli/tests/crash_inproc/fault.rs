//! The fault hook of host A: a `Backend` that wraps `DirBackend` (D-01).
//!
//! The hook comes in only through `AppBuilder::backend`. It counts the calls
//! of host A that change the shared store (`SharedPacks::write`,
//! `write_shared`, `remove`; `Values::swap`, `remove`, `remove_if`). Reads and
//! lists do not count: a background reader would make the count change from
//! run to run. The label of a call is `<thread name>:<call>:<Space>` (`Pack`
//! for a pack call); the hook counts the calls of each label.
//!
//! The stop fires in one of two ways (`StopAt`). After an op: the load calls
//! `fire` (D-02, plan 46-01). At a visit: the n-th call of a class
//! (`Class`) fires the stop, and that call halts before it reaches the store
//! (D-02, D-03). The thread name tells a renewal of the lease from a commit:
//! both swap `Space::Branch`.
//!
//! After the stop fired, each call of host A halts, reads too. The halt is a
//! loop of sleeps of `poll` on the shared `ManualClock`, so the clock sees a
//! halted thread as a thread in a clock wait and can move on. The halt comes
//! before the call reaches the inner object, so a halted thread holds no lock
//! of the shared directory. A halted host gives nothing back (no lease, no
//! close), as a crashed process. At the release, each halted call and each
//! later call fails at once with an I/O error.
//!
//! The hold (`hold_packs`, plan 71-10) is not a stop: while it is on, each
//! pack write of host A waits in clock sleeps of `poll` before the inner
//! write, and then writes. So the store is slow, not dead: a real stall of
//! the engine (its upload slots stay full). `let_one` lets one held write
//! go on. A held write that sees the stop halts as any other call.
//!
//! A fault can count the visits of its stop from a later point (`disarm`,
//! then `arm`): the n-th call of the class after `arm` fires the stop.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use slicefs::{Backend, DirBackend, FileSync, Location, Parts};
use storage::{ErrorKind, Listed, PackName, SharedPacks, Space, StoreError, Values, Version};
use storage_engine::{Clock, ManualClock};

/// The name of the renew thread of a writer lease (`slicefs::lease`).
pub const RENEW_THREAD: &str = "lease-renew";
/// The name of the commit timer thread (`slicefs::commit_timer`).
pub const COMMIT_THREAD: &str = "slicefs-commit";

/// A class of the calls that change the store (D-02).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Each call that changes the store.
    Any,
    /// A pack write (`write`, `write_shared`), on any thread.
    PackWrite,
    /// A swap of `Space::Branch` on the commit timer thread.
    CommitSwap,
    /// A swap of `Space::Branch` on the renew thread.
    RenewSwap,
}

impl Class {
    /// True when the call `call` on `space` of the thread `thread` is of this class.
    pub fn holds(self, thread: &str, call: &str, space: Option<Space>) -> bool {
        let branch_swap = call == "values.swap" && space == Some(Space::Branch);
        match self {
            Class::Any => true,
            Class::PackWrite => matches!(call, "packs.write" | "packs.write_shared"),
            Class::CommitSwap => branch_swap && thread == COMMIT_THREAD,
            Class::RenewSwap => branch_swap && thread == RENEW_THREAD,
        }
    }
}

/// Where the stop of a round fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopAt {
    /// The load calls `HostFault::fire` after its last op.
    AfterOp,
    /// The n-th (from 1) call of `class` fires the stop and halts.
    Visit { class: Class, n: u64 },
}

/// The label of a call: `<thread name>:<call>:<Space>`, `Pack` for a pack.
fn label_of(thread: &str, call: &str, space: Option<Space>) -> String {
    let place = space.map_or_else(|| "Pack".to_string(), |s| format!("{s:?}"));
    format!("{thread}:{call}:{place}")
}

/// The fault state of one host. All the stores that the host opens share it.
pub struct HostFault {
    clock: Arc<ManualClock>,
    /// The length of one clock sleep of a halted thread.
    poll: Duration,
    /// Where the stop fires.
    stop: StopAt,
    /// The count of the calls of the class of a `StopAt::Visit` stop.
    hits: AtomicU64,
    /// The count of the calls that change the store, before the stop.
    visits: AtomicU64,
    /// The count of the calls that change the store of each label, before
    /// the stop.
    per_label: Mutex<BTreeMap<String, u64>>,
    /// The names of the threads that called the store (all calls).
    threads: Mutex<BTreeSet<String>>,
    /// The label of the stop, once it fired.
    fired: OnceLock<String>,
    /// The count of the threads that are halted now.
    parked: AtomicUsize,
    /// The labels (`<thread name>:<call>:<Space>`) of the halted calls, in
    /// the order they halted.
    halted: Mutex<Vec<String>>,
    /// Set at the end of the round: each halted call returns an error.
    released: AtomicBool,
    /// While set, each pack write waits in clock sleeps before the inner
    /// write (`hold_packs`).
    holding: AtomicBool,
    /// The count of the pack writes that are in the hold now.
    held: AtomicUsize,
    /// The thread names of the pack writes that are in the hold now.
    held_by: Mutex<Vec<String>>,
    /// The count of held writes that may go on (`let_one`).
    let_go: AtomicUsize,
    /// The count of the pack writes that started (each call of `write` and
    /// `write_shared`).
    started: AtomicU64,
    /// The count of the pack writes that returned (ok or error): the engine
    /// counts one store progress for each such end of an upload.
    ended: AtomicU64,
    /// While clear, the calls of the class of a `StopAt::Visit` stop do not
    /// count (`disarm`, `arm`).
    armed: AtomicBool,
}

impl HostFault {
    /// A fault with the after-op stop.
    pub fn new(clock: Arc<ManualClock>, poll: Duration) -> Arc<HostFault> {
        Self::with_stop(clock, poll, StopAt::AfterOp)
    }

    /// A fault whose stop fires at `stop`.
    pub fn with_stop(clock: Arc<ManualClock>, poll: Duration, stop: StopAt) -> Arc<HostFault> {
        Arc::new(HostFault {
            clock,
            poll,
            stop,
            hits: AtomicU64::new(0),
            visits: AtomicU64::new(0),
            per_label: Mutex::new(BTreeMap::new()),
            threads: Mutex::new(BTreeSet::new()),
            fired: OnceLock::new(),
            parked: AtomicUsize::new(0),
            halted: Mutex::new(Vec::new()),
            released: AtomicBool::new(false),
            holding: AtomicBool::new(false),
            held: AtomicUsize::new(0),
            held_by: Mutex::new(Vec::new()),
            let_go: AtomicUsize::new(0),
            started: AtomicU64::new(0),
            ended: AtomicU64::new(0),
            armed: AtomicBool::new(true),
        })
    }

    /// Turn the hold of the pack writes on or off. While it is on, each pack
    /// write of host A (after its count and its stop check) waits in clock
    /// sleeps of `poll` until the hold is off, `let_one` picks it, or the
    /// stop fired; then it goes on to the inner write. It never fails a
    /// write by itself.
    pub fn hold_packs(&self, on: bool) {
        self.holding.store(on, Ordering::SeqCst);
    }

    /// Let one held pack write go on: the first held write that wakes takes it.
    pub fn let_one(&self) {
        self.let_go.fetch_add(1, Ordering::SeqCst);
    }

    /// The count of the pack writes that are in the hold now.
    pub fn held(&self) -> usize {
        self.held.load(Ordering::SeqCst)
    }

    /// The count of the pack writes of host A that returned, ok or error.
    /// When the engine has counted each of these ends, its store progress
    /// (`ChunkStore::progress`) is equal to it.
    pub fn ended_writes(&self) -> u64 {
        self.ended.load(Ordering::SeqCst)
    }

    /// The count of the held pack writes whose thread name starts with `prefix`.
    pub fn held_on(&self, prefix: &str) -> usize {
        self.held_threads().iter().filter(|t| t.starts_with(prefix)).count()
    }

    /// The thread names of the held pack writes.
    pub fn held_threads(&self) -> Vec<String> {
        self.held_by.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// True when each pack write of host A that started is in the hold (a
    /// clock sleep) or returned, and the engine counted each end
    /// (`progress` is its store progress). Then no write runs off the
    /// clock, and a move of the clock cannot pass an end of an upload that
    /// the engine has not counted yet (#851).
    pub fn writes_settled(&self, progress: u64) -> bool {
        let ended = self.ended.load(Ordering::SeqCst);
        let started = self.started.load(Ordering::SeqCst);
        started - ended == self.held() as u64 && progress == ended
    }

    /// From now, the calls of the class of a `StopAt::Visit` stop do not
    /// count, until `arm`.
    pub fn disarm(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }

    /// Count the calls of the class of a `StopAt::Visit` stop from now: the
    /// n-th call of the class after this call fires the stop.
    pub fn arm(&self) {
        self.hits.store(0, Ordering::SeqCst);
        self.armed.store(true, Ordering::SeqCst);
    }

    /// Take one `let_one`, if there is one.
    fn take_let_go(&self) -> bool {
        let mut n = self.let_go.load(Ordering::SeqCst);
        while n > 0 {
            match self.let_go.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return true,
                Err(now) => n = now,
            }
        }
        false
    }

    /// The hold of one pack write: true when the write waited in it.
    fn hold(&self) -> bool {
        if !self.holding.load(Ordering::SeqCst) {
            return false;
        }
        let me = std::thread::current().name().unwrap_or("unnamed").to_string();
        self.held_by.lock().unwrap_or_else(PoisonError::into_inner).push(me.clone());
        self.held.fetch_add(1, Ordering::SeqCst);
        while self.holding.load(Ordering::SeqCst) && self.fired.get().is_none() {
            if self.take_let_go() {
                break;
            }
            self.clock.sleep(self.poll);
        }
        self.held.fetch_sub(1, Ordering::SeqCst);
        {
            let mut by = self.held_by.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(i) = by.iter().position(|t| *t == me) {
                by.remove(i);
            }
        }
        true
    }

    /// A pack write: the count and the stop check, the hold, and (after a
    /// hold) the stop check again, so a write held across the stop halts.
    fn before_pack_write(&self, call: &'static str) -> storage::Result<()> {
        self.before_change(call, None)?;
        if self.hold() {
            self.before_any(call, None)?;
        }
        Ok(())
    }

    /// Stop the host now (the after-op stop): each later call halts.
    pub fn fire(&self, label: &str) {
        let _ = self.fired.set(label.to_string());
    }

    /// The label of the stop, if it fired.
    pub fn label(&self) -> Option<&str> {
        self.fired.get().map(String::as_str)
    }

    /// Where the stop fires.
    pub fn stop_at(&self) -> StopAt {
        self.stop
    }

    /// The count of the calls that changed the store before the stop.
    pub fn visits(&self) -> u64 {
        self.visits.load(Ordering::SeqCst)
    }

    /// The count of the calls that changed the store before the stop, by label.
    pub fn per_label(&self) -> BTreeMap<String, u64> {
        self.per_label.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The names of the threads that called the store.
    pub fn threads(&self) -> BTreeSet<String> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner).clone()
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

    /// Halt the calling thread at `label` until the release: a loop of clock
    /// sleeps. The load thread calls it at an op boundary after the stop fired.
    pub fn halt(&self, label: &str) {
        if self.is_released() {
            return;
        }
        self.halted.lock().unwrap_or_else(PoisonError::into_inner).push(label.to_string());
        self.parked.fetch_add(1, Ordering::SeqCst);
        while !self.is_released() {
            self.clock.sleep(self.poll);
        }
        self.parked.fetch_sub(1, Ordering::SeqCst);
    }

    /// Before a call that changes the store: count it, and fire the stop at
    /// the n-th call of the class of a `StopAt::Visit` stop.
    fn before_change(&self, call: &'static str, space: Option<Space>) -> storage::Result<()> {
        if self.fired.get().is_none() {
            let me = std::thread::current();
            let thread = me.name().unwrap_or("unnamed");
            let label = label_of(thread, call, space);
            self.visits.fetch_add(1, Ordering::SeqCst);
            *self.per_label.lock().unwrap_or_else(PoisonError::into_inner).entry(label.clone()).or_default() += 1;
            if let StopAt::Visit { class, n } = self.stop
                && self.armed.load(Ordering::SeqCst)
                && class.holds(thread, call, space)
                && self.hits.fetch_add(1, Ordering::SeqCst) + 1 == n
            {
                let _ = self.fired.set(label);
            }
        }
        self.before_any(call, space)
    }

    /// Before each call: a stopped host halts here, before the inner object.
    fn before_any(&self, call: &'static str, space: Option<Space>) -> storage::Result<()> {
        let me = std::thread::current();
        let thread = me.name().unwrap_or("unnamed");
        {
            let mut seen = self.threads.lock().unwrap_or_else(PoisonError::into_inner);
            if !seen.contains(thread) {
                seen.insert(thread.to_string());
            }
        }
        if self.fired.get().is_none() {
            return Ok(());
        }
        self.halt(&label_of(thread, call, space));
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
        // No sync, as the `App` of a round (`hosts::app`).
        let inner = DirBackend.connect_with(at, home, FileSync::Skip)?;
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
        self.fault.started.fetch_add(1, Ordering::SeqCst);
        let r = self.fault.before_pack_write("packs.write").and_then(|()| self.inner.write(name, data));
        self.fault.ended.fetch_add(1, Ordering::SeqCst);
        r
    }

    fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.fault.started.fetch_add(1, Ordering::SeqCst);
        let r = self.fault.before_pack_write("packs.write_shared").and_then(|()| self.inner.write_shared(name, data));
        self.fault.ended.fetch_add(1, Ordering::SeqCst);
        r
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

    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        storage::SharedPacks::snap_write(&*self.inner, name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::snap_read(&*self.inner, name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::snap_each(&*self.inner, f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        storage::SharedPacks::snap_remove(&*self.inner, names)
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
