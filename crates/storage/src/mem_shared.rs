//! An in-memory shared backend with fault switches, for tests.
//!
//! [`MemShared`] is [`SharedPacks`] and [`Values`] in RAM, so the engine can
//! run in a unit test with no disk. Packs are in RAM as whole `Vec`s, which is
//! fine for a test backend: a call copies a pack once and no more.
//!
//! One mutex guards all state, and no call does I/O under it. A hold waits on
//! a condition variable of that mutex.
//!
//! # Model rules
//!
//! These rules replace the three rules of the old `MemIo` model:
//!
//! 1. A failed journal sync makes no record durable. This is `MemStore`
//!    (`Sync::Lost`) and does not change.
//! 2. A pack is durable when [`SharedPacks::write`] returns Ok. A pack whose
//!    write failed may be absent, but it is never partial. This replaces "a
//!    new file is durable in its directory only after `sync_dir`".
//! 3. The remove of a pack is durable when `remove` returns Ok.
//!
//! # Switches
//!
//! Each switch that fires counts in [`MemShared::fired`]. A test asserts that
//! the count is above 0, so a switch that does nothing fails its own test.

use crate::{
    check_key, check_pack, check_snap, check_value, read_snap, ErrorKind, Listed, PackKey,
    PackName, Result, SharedPacks, SnapName, Space, StoreError, Values, Version,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const MAX_PACK: u64 = 64 << 20;

/// A held call waits at most this long, so a test that fails before it lets
/// go still ends.
const HOLD_MAX: Duration = Duration::from_secs(10);

/// The switches that count in [`MemShared::fired`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Switch {
    /// A pack write that the space limit refused.
    SpaceLeft,
    /// A pack read that [`MemShared::fail_reads`] failed.
    FailReads,
    /// A pack read that [`MemShared::fail_reads_after`] failed.
    FailReadsAfter,
    /// The pack read that [`MemShared::fail_read_once_after`] failed.
    FailReadOnce,
    /// A pack write that a write switch failed.
    FailWrites,
    /// A swap that a swap switch failed.
    FailSwaps,
    /// A pack write that a hold parked.
    HoldWrites,
    /// A swap that a hold parked.
    HoldSwaps,
    /// A pack read that a hold parked.
    HoldReads,
    /// A pack remove that [`MemShared::fail_removes`] failed.
    FailRemoves,
    /// A call of [`MemShared::crash`].
    Crash,
    /// A call of [`MemShared::damage`].
    Damage,
}

const SWITCHES: usize = Switch::Damage as usize + 1;

#[derive(Default)]
struct State {
    packs: BTreeMap<PackKey, Vec<u8>>,
    /// The snapshot objects.
    snaps: BTreeMap<PackKey, Vec<u8>>,
    values: BTreeMap<(Space, String), (Vec<u8>, Version)>,
    /// The last version that was given.
    count: u64,
    /// Rises with each crash. A held call of an older one is dropped.
    epoch: u64,
    space_left: Option<u64>,
    fail_reads: bool,
    fail_reads_after: Option<u32>,
    fail_read_once_after: Option<u32>,
    fail_writes: bool,
    fail_next_writes: u32,
    fail_write_after: Option<u32>,
    fail_next_swaps: u32,
    fail_swap_after: Option<u32>,
    fail_removes: bool,
    /// Per hold: on, and the calls that wait.
    hold: [(bool, usize); 3],
    /// A held call waits until the hold is off or a crash, with no
    /// `HOLD_MAX` (see [`MemShared::hold_with_no_cap`]).
    no_hold_cap: bool,
}

const WRITES: usize = 0;
const SWAPS: usize = 1;
const READS: usize = 2;

/// True when a counter that skips `n` calls says that this one fails.
fn once_after(n: &mut Option<u32>) -> bool {
    match n {
        Some(0) => {
            *n = None;
            true
        }
        Some(k) => {
            *k -= 1;
            false
        }
        None => false,
    }
}

fn countdown(n: &mut u32) -> bool {
    let on = *n > 0;
    *n = n.saturating_sub(1);
    on
}

fn test_says(kind: ErrorKind, op: &'static str) -> StoreError {
    StoreError::with(kind, op, "the test says so")
}

/// The backend. It is [`SharedPacks`] and [`Values`].
#[derive(Default)]
pub struct MemShared {
    state: Mutex<State>,
    wake: Condvar,
    fired: [AtomicU64; SWITCHES],
}

impl MemShared {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn fire(&self, s: Switch) {
        self.fired[s as usize].fetch_add(1, Ordering::SeqCst);
    }

    /// How often a switch made a call fail, wait or change.
    pub fn fired(&self, s: Switch) -> u64 {
        self.fired[s as usize].load(Ordering::SeqCst)
    }

    /// The bytes of all packs that are there now (a test looks at how much a
    /// store holds, after the front synced).
    pub fn pack_bytes(&self) -> u64 {
        self.lock().packs.values().map(|p| p.len() as u64).sum()
    }

    /// How many packs are there now.
    pub fn pack_count(&self) -> usize {
        self.lock().packs.len()
    }

    /// Writes may add at most `bytes` more. Then they fail with NoSpace and
    /// store nothing. `None` lifts the limit.
    pub fn set_space_left(&self, bytes: Option<u64>) {
        self.lock().space_left = bytes;
    }

    /// Every pack read fails with Io.
    pub fn fail_reads(&self, on: bool) {
        self.lock().fail_reads = on;
    }

    /// The next `n` pack reads work, then each fails until
    /// [`MemShared::clear_fail_reads_after`].
    pub fn fail_reads_after(&self, n: u32) {
        self.lock().fail_reads_after = Some(n);
    }

    /// Ends [`MemShared::fail_reads_after`].
    pub fn clear_fail_reads_after(&self) {
        self.lock().fail_reads_after = None;
    }

    /// After `skip` more good pack reads, the next one fails once.
    pub fn fail_read_once_after(&self, skip: u32) {
        self.lock().fail_read_once_after = Some(skip);
    }

    /// Ends [`MemShared::fail_read_once_after`]: the good reads that were left
    /// before the failure, or `None` when it fired or was not set.
    pub fn take_fail_read_once_after(&self) -> Option<u32> {
        self.lock().fail_read_once_after.take()
    }

    /// Every pack write fails with Io and stores nothing.
    pub fn fail_writes(&self, on: bool) {
        self.lock().fail_writes = on;
    }

    /// The next `n` pack writes fail.
    pub fn fail_next_writes(&self, n: u32) {
        self.lock().fail_next_writes = n;
    }

    /// After `skip` more good pack writes, the next one fails once.
    pub fn fail_write_after(&self, skip: u32) {
        self.lock().fail_write_after = Some(skip);
    }

    /// The next `n` swaps fail with Io and change nothing.
    pub fn fail_next_swaps(&self, n: u32) {
        self.lock().fail_next_swaps = n;
    }

    /// After `skip` more good swaps, the next one fails once.
    pub fn fail_swap_after(&self, skip: u32) {
        self.lock().fail_swap_after = Some(skip);
    }

    /// While on, a pack write waits until it is off.
    pub fn hold_writes(&self, on: bool) {
        self.set_hold(WRITES, on);
    }

    /// The pack writes that wait now.
    pub fn held_writes(&self) -> usize {
        self.lock().hold[WRITES].1
    }

    /// While on, a held call waits until its hold is off (or a crash), and
    /// not at most `HOLD_MAX` of real time. For a test in which the end of a
    /// hold must be an event only, and real time must not end it. Such a test
    /// must turn each hold off itself, also when it fails (a guard that drops).
    pub fn hold_with_no_cap(&self, on: bool) {
        self.lock().no_hold_cap = on;
        self.wake.notify_all();
    }

    /// While on, a swap waits until it is off.
    pub fn hold_swaps(&self, on: bool) {
        self.set_hold(SWAPS, on);
    }

    /// The swaps that wait now.
    pub fn held_swaps(&self) -> usize {
        self.lock().hold[SWAPS].1
    }

    /// While on, a pack read waits until it is off.
    pub fn hold_reads(&self, on: bool) {
        self.set_hold(READS, on);
    }

    /// The pack reads that wait now.
    pub fn held_reads(&self) -> usize {
        self.lock().hold[READS].1
    }

    /// Every pack remove fails with Io and removes nothing.
    pub fn fail_removes(&self, on: bool) {
        self.lock().fail_removes = on;
    }

    /// The process dies. A write or a swap that waits in a hold is dropped, and
    /// its call gives an error. What finished stays.
    pub fn crash(&self) {
        self.lock().epoch += 1;
        self.fire(Switch::Crash);
        self.wake.notify_all();
    }

    /// Flips the byte of a pack at `offset`.
    ///
    /// # Panics
    ///
    /// When the pack or the offset is not there.
    pub fn damage(&self, name: PackName, offset: u64) {
        let mut s = self.lock();
        let data = s.packs.get_mut(&name.key).expect("the pack is there");
        data[offset as usize] ^= 0xff;
        drop(s);
        self.fire(Switch::Damage);
    }

    fn set_hold(&self, which: usize, on: bool) {
        self.lock().hold[which].0 = on;
        self.wake.notify_all();
    }

    /// Waits while the hold is on. Gives an error when a crash came meanwhile.
    fn park<'a>(
        &'a self,
        mut s: MutexGuard<'a, State>,
        which: usize,
        switch: Switch,
        op: &'static str,
    ) -> Result<MutexGuard<'a, State>> {
        if !s.hold[which].0 {
            return Ok(s);
        }
        self.fire(switch);
        let epoch = s.epoch;
        let end = Instant::now() + HOLD_MAX;
        s.hold[which].1 += 1;
        while s.hold[which].0 && s.epoch == epoch {
            if s.no_hold_cap {
                s = self.wake.wait(s).unwrap_or_else(|e| e.into_inner());
                continue;
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = self
                .wake
                .wait_timeout(s, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        s.hold[which].1 -= 1;
        match s.epoch == epoch {
            true => Ok(s),
            false => Err(test_says(ErrorKind::Io, op)),
        }
    }

    fn next_version(s: &mut State) -> Version {
        s.count += 1;
        Version(s.count.to_be_bytes().to_vec())
    }

    /// True when a swap switch fails this swap.
    fn swap_fails(&self, s: &mut State) -> bool {
        let fails = countdown(&mut s.fail_next_swaps) || once_after(&mut s.fail_swap_after);
        if fails {
            self.fire(Switch::FailSwaps);
        }
        fails
    }
}

impl SharedPacks for MemShared {
    fn max_pack(&self) -> u64 {
        MAX_PACK
    }

    fn write(&self, name: PackName, data: &[u8]) -> Result<()> {
        let op = "write";
        check_pack(MAX_PACK, name, data)?;
        let mut s = self.park(self.lock(), WRITES, Switch::HoldWrites, op)?;
        let fails = countdown(&mut s.fail_next_writes)
            || once_after(&mut s.fail_write_after)
            || s.fail_writes;
        if fails {
            drop(s);
            self.fire(Switch::FailWrites);
            return Err(test_says(ErrorKind::Io, op));
        }
        // A key is written once.
        if s.packs.contains_key(&name.key) {
            return Err(StoreError::new(ErrorKind::AlreadyExists, op));
        }
        if let Some(left) = s.space_left.as_mut() {
            if data.len() as u64 > *left {
                drop(s);
                self.fire(Switch::SpaceLeft);
                return Err(test_says(ErrorKind::NoSpace, op));
            }
            *left -= data.len() as u64;
        }
        s.packs.insert(name.key, data.to_vec());
        Ok(())
    }

    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let op = "read";
        let mut s = self.park(self.lock(), READS, Switch::HoldReads, op)?;
        let after = match s.fail_reads_after.as_mut() {
            Some(0) => true,
            Some(n) => {
                *n -= 1;
                false
            }
            None => false,
        };
        let once = once_after(&mut s.fail_read_once_after);
        let all = s.fail_reads;
        for (on, switch) in [
            (all, Switch::FailReads),
            (after, Switch::FailReadsAfter),
            (once, Switch::FailReadOnce),
        ] {
            if on {
                drop(s);
                self.fire(switch);
                return Err(test_says(ErrorKind::Io, op));
            }
        }
        let data = s
            .packs
            .get(&name.key)
            .ok_or_else(|| StoreError::new(ErrorKind::NotFound, op))?;
        let from = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        let n = buf.len().min(data.len() - from);
        buf[..n].copy_from_slice(&data[from..from + n]);
        Ok(n)
    }

    fn remove(&self, names: &[PackName]) -> Result<()> {
        let mut s = self.lock();
        if s.fail_removes {
            drop(s);
            self.fire(Switch::FailRemoves);
            return Err(test_says(ErrorKind::Io, "remove"));
        }
        for name in names {
            s.packs.remove(&name.key);
        }
        Ok(())
    }

    /// Gives a copy of the names first, so the callback runs with no lock.
    fn each(&self, f: &mut dyn FnMut(Listed) -> Result<()>) -> Result<()> {
        let all: Vec<Listed> = self
            .lock()
            .packs
            .iter()
            .map(|(key, d)| {
                let len = d.len() as u64;
                let name = PackName { key: *key, len };
                Listed { name, len, sure: true }
            })
            .collect();
        all.into_iter().try_for_each(f)
    }

    /// Reads the file first, with no lock: a test object is small.
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> Result<()> {
        check_snap(name, from)?;
        let len = usize::try_from(name.len)
            .map_err(|_| StoreError::unsupported("snap_write", "too long for this host"))?;
        let mut data = vec![0; len];
        read_snap(from, 0, &mut data)?;
        let mut s = self.lock();
        if s.snaps.contains_key(&name.key) {
            return Err(StoreError::new(ErrorKind::AlreadyExists, "snap_write"));
        }
        s.snaps.insert(name.key, data);
        Ok(())
    }

    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize> {
        let s = self.lock();
        let data = s
            .snaps
            .get(&name.key)
            .ok_or_else(|| StoreError::new(ErrorKind::NotFound, "snap_read"))?;
        let from = usize::try_from(off).unwrap_or(usize::MAX).min(data.len());
        let n = buf.len().min(data.len() - from);
        buf[..n].copy_from_slice(&data[from..from + n]);
        Ok(n)
    }

    /// Gives a copy of the names first, so the callback runs with no lock.
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()> {
        let all: Vec<SnapName> = self
            .lock()
            .snaps
            .iter()
            .map(|(key, d)| SnapName { key: *key, len: d.len() as u64 })
            .collect();
        all.into_iter().try_for_each(f)
    }

    fn snap_remove(&self, names: &[SnapName]) -> Result<()> {
        let mut s = self.lock();
        for name in names {
            s.snaps.remove(&name.key);
        }
        Ok(())
    }
}

impl Values for MemShared {
    fn get(&self, space: Space, key: &str) -> Result<Option<(Vec<u8>, Version)>> {
        check_key("get", key)?;
        Ok(self.lock().values.get(&(space, key.to_string())).cloned())
    }

    fn swap(
        &self,
        space: Space,
        key: &str,
        expected: Option<&Version>,
        new: &[u8],
    ) -> Result<Version> {
        let op = "swap";
        check_key(op, key)?;
        check_value(op, new)?;
        let mut s = self.park(self.lock(), SWAPS, Switch::HoldSwaps, op)?;
        if self.swap_fails(&mut s) {
            return Err(test_says(ErrorKind::Io, op));
        }
        let at = (space, key.to_string());
        if s.values.get(&at).map(|(_, v)| v) != expected {
            return Err(StoreError::new(ErrorKind::CasConflict, op));
        }
        let version = Self::next_version(&mut s);
        s.values.insert(at, (new.to_vec(), version.clone()));
        Ok(version)
    }

    fn remove(&self, space: Space, key: &str) -> Result<()> {
        check_key("remove", key)?;
        self.lock().values.remove(&(space, key.to_string()));
        Ok(())
    }

    fn remove_if(&self, space: Space, key: &str, version: &Version) -> Result<()> {
        let op = "remove_if";
        check_key(op, key)?;
        let mut s = self.lock();
        let at = (space, key.to_string());
        match s.values.get(&at) {
            None => Ok(()),
            Some((_, v)) if v != version => Err(StoreError::new(ErrorKind::CasConflict, op)),
            Some(_) => {
                s.values.remove(&at);
                Ok(())
            }
        }
    }

    fn list(
        &self,
        space: Space,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(String, u64)>> {
        let s = self.lock();
        let start = match after {
            Some(a) if a > prefix => a,
            _ => prefix,
        };
        let page = s
            .values
            .range((space, start.to_string())..)
            .take_while(|((sp, k), _)| *sp == space && k.starts_with(prefix))
            .filter(|((_, k), _)| after.is_none_or(|a| k.as_str() > a))
            .take(limit.max(1))
            .map(|((_, k), (v, _))| (k.clone(), v.len() as u64))
            .collect();
        Ok(page)
    }
}
