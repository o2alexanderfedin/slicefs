//! The device and the key-value store that the world was given, with the
//! steps, the crash and the faults of the world in front of them.
//!
//! Not counted as calls: the limits, the programs, the counters, the knobs
//! and `power_loss`. `poll` is a call but no step, so a loop of polls does
//! not move the crash point.

use crate::faults::Cond;
use crate::{FaultWorld, State};
use lab_facade::{
    CmdId, CmdStatus, Completion, DevOp, Device, DeviceCounters, DeviceInfo, Knob, KvCond, KvInfo,
    KvSpace, RangeSet, Result, SlmRange, Space, names,
};
use std::sync::MutexGuard;

impl FaultWorld {
    /// The store itself. `World::kv` gives the world only with a store.
    fn inner_kv(&self) -> &dyn KvSpace {
        self.kv.as_deref().expect("the world has a store")
    }

    /// The device itself. `World::device` gives the world only with one.
    fn inner_device(&self) -> &dyn Device {
        self.device.as_deref().expect("the world has a device")
    }

    /// The start of a call that changes something.
    fn change(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.step(space, op)?;
        s.fail(space, op, Cond::None)?;
        Ok(s)
    }

    /// The start of a call that changes nothing.
    fn see(&self, space: Space, op: &'static str) -> Result<MutexGuard<'_, State>> {
        let mut s = self.look(space, op)?;
        s.fail(space, op, Cond::None)?;
        Ok(s)
    }

    /// The device counts its bytes itself, so only the size of a call counts.
    fn one_call(&self, n: usize) {
        self.meter.max(names::MAX_CALL_BYTES, n as u64);
    }
}

impl KvSpace for FaultWorld {
    fn info(&self) -> KvInfo {
        self.inner_kv().info()
    }

    fn store(&self, key: &[u8], value: &[u8], cond: KvCond) -> Result<()> {
        let mut s = self.change(Space::Kv, "store")?;
        self.inner_kv().store(key, value, cond)?;
        self.wrote(value.len());
        s.lost(Space::Kv, "store")
    }

    fn retrieve(&self, key: &[u8], buf: &mut [u8]) -> Result<u64> {
        let mut s = self.see(Space::Kv, "retrieve")?;
        let len = self.inner_kv().retrieve(key, buf)?;
        let n = len.min(buf.len() as u64) as usize;
        s.corrupt(Space::Kv, "retrieve", &mut buf[..n]);
        self.read(n);
        Ok(len)
    }

    fn exist(&self, key: &[u8]) -> Result<bool> {
        let _s = self.see(Space::Kv, "exist")?;
        self.inner_kv().exist(key)
    }

    fn delete(&self, key: &[u8]) -> Result<()> {
        let mut s = self.change(Space::Kv, "delete")?;
        self.inner_kv().delete(key)?;
        s.lost(Space::Kv, "delete")
    }

    fn list(&self, start: Option<&[u8]>, max: usize) -> Result<Vec<Vec<u8>>> {
        let mut s = self.see(Space::Kv, "list")?;
        let mut keys = self.inner_kv().list(start, max)?;
        s.distort(Space::Kv, "list", &mut keys, max);
        Ok(keys)
    }

    fn flush(&self) -> Result<()> {
        let _s = self.sync_step(Space::Kv, "flush")?;
        self.inner_kv().flush()
    }

    fn power_loss(&self) {
        self.inner_kv().power_loss();
    }
}

impl Device for FaultWorld {
    fn info(&self) -> DeviceInfo {
        self.inner_device().info()
    }

    fn programs(&self) -> Vec<DevOp> {
        self.inner_device().programs()
    }

    fn activate(&self, op: DevOp, on: bool) -> Result<CmdStatus> {
        let _s = self.change(Space::Device, "activate")?;
        self.inner_device().activate(op, on)
    }

    fn zone_append(&self, zone: u32, data: &[u8]) -> Result<u64> {
        let _s = self.change(Space::Device, "zone_append")?;
        self.one_call(data.len());
        self.inner_device().zone_append(zone, data)
    }

    fn zone_read(&self, zone: u32, off: u64, buf: &mut [u8]) -> Result<()> {
        let mut s = self.see(Space::Device, "zone_read")?;
        self.one_call(buf.len());
        self.inner_device().zone_read(zone, off, buf)?;
        s.corrupt(Space::Device, "zone_read", buf);
        Ok(())
    }

    fn zone_reset(&self, zone: u32) -> Result<()> {
        let _s = self.change(Space::Device, "zone_reset")?;
        self.inner_device().zone_reset(zone)
    }

    fn flush(&self) -> Result<()> {
        let _s = self.sync_step(Space::Device, "flush")?;
        self.inner_device().flush()
    }

    fn slm_write(&self, off: u64, data: &[u8]) -> Result<()> {
        let _s = self.change(Space::Device, "slm_write")?;
        self.one_call(data.len());
        self.inner_device().slm_write(off, data)
    }

    fn slm_read(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        let mut s = self.see(Space::Device, "slm_read")?;
        self.one_call(buf.len());
        self.inner_device().slm_read(off, buf)?;
        s.corrupt(Space::Device, "slm_read", buf);
        Ok(())
    }

    fn copy_zone_to_slm(&self, zone: u32, off: u64, to: SlmRange) -> Result<()> {
        let _s = self.change(Space::Device, "copy_zone_to_slm")?;
        self.inner_device().copy_zone_to_slm(zone, off, to)
    }

    fn copy_slm_to_zone(&self, from: SlmRange, zone: u32) -> Result<u64> {
        let _s = self.change(Space::Device, "copy_slm_to_zone")?;
        self.inner_device().copy_slm_to_zone(from, zone)
    }

    fn make_range_set(&self, ranges: &[SlmRange]) -> Result<RangeSet> {
        let _s = self.change(Space::Device, "make_range_set")?;
        self.inner_device().make_range_set(ranges)
    }

    fn drop_range_set(&self, set: RangeSet) -> Result<CmdStatus> {
        let _s = self.change(Space::Device, "drop_range_set")?;
        self.inner_device().drop_range_set(set)
    }

    fn submit(&self, op: DevOp, set: RangeSet, params: &[u8]) -> Result<CmdId> {
        let _s = self.change(Space::Device, "submit")?;
        self.inner_device().submit(op, set, params)
    }

    fn poll(&self) -> Option<Completion> {
        let _s = self.look(Space::Device, "poll").ok()?;
        self.inner_device().poll()
    }

    fn counters(&self) -> DeviceCounters {
        self.inner_device().counters()
    }

    fn set_knob(&self, op: DevOp, k: Knob) {
        self.inner_device().set_knob(op, k);
    }

    fn power_loss(&self) {
        self.inner_device().power_loss();
    }
}
