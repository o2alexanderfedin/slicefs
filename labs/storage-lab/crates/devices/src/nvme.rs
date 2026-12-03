//! The device mock.
//!
//! - `submit` puts a command in a queue. `poll` takes any command of the
//!   queue (seeded), runs it and gives its completion. So the input of a
//!   command is read at `poll`, and the completions have no order.
//! - A program works on a copy of its output range. The bytes go back only
//!   when it ends with Ok, so a command that does not end with Ok changes
//!   nothing.
//! - A range set and a program are in use while a command in the queue will
//!   run with them.
//! - A handle is never used again, also not after a power loss.
//! - `set_knob` acts on the commands that are submitted after it.
//! - `Knob::Wrong` gives Ok and a wrong output. The count agrees with the
//!   wrong output. So the count can be equal to the right one.
//! - With `Knob::LostCompletion` the program runs or it does not (seeded).
//!   `poll` goes on to the next command.
//!
//! What a caller gets when something is wrong:
//!
//! | What is wrong | Answer |
//! |---|---|
//! | host transfer, number of ranges or number of sets over the limit | Err Unsupported |
//! | a range outside the SLM, a zone that does not exist, a read past the end of a zone | Err Io |
//! | a zone has no room | Err NoSpace (a program: ProgramFailed) |
//! | one active program too many | `activate` gives Refused |
//! | a program in use is switched off | `activate` gives InUse |
//! | a range set in use is dropped | `drop_range_set` gives InUse |
//! | an unknown range set is dropped | `drop_range_set` gives InvalidRange |
//! | parameters over the limit | completion Refused |
//! | the program is not active | completion NotActive |
//! | unknown range set, wrong number of ranges, a range too small | completion InvalidRange |
//! | bad parameters, bad input | completion ProgramFailed |
//!
//! Host to device counts `slm_write`, `zone_append` and the parameters of a
//! command. Device to host counts the two reads. The host transfer limit is
//! not a limit for a copy inside the device.

use crate::programs;
use crate::{bad_address, over_limit, span};
use lab_facade::{
    CmdId, CmdStatus, Completion, DevOp, Device, DeviceCounters, DeviceInfo, ErrorKind, Knob,
    RangeSet, Result, Rng, SlmRange, StoreError,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

/// The limits of the stock mock. The number and the size of the zones are
/// free choices.
pub const DEVICE_INFO: DeviceInfo = DeviceInfo {
    slm_bytes: 16 << 20,
    max_transfer_bytes: 4 << 20,
    max_ranges: 64,
    max_range_sets: 32,
    max_active: 8,
    max_param_bytes: 4096,
    zones: 16,
    zone_bytes: 16 << 20,
};

const PROGRAMS: [DevOp; 6] = [
    DevOp::VerifyHash,
    DevOp::Decompress,
    DevOp::GcFilter,
    DevOp::ExistsBatch,
    DevOp::CompactCopy,
    DevOp::Chunk,
];

#[derive(Default)]
struct Zone {
    data: Vec<u8>,
    /// How many bytes of `data` are durable.
    durable: usize,
    /// The durable bytes from before a reset that is not durable.
    before_reset: Option<Vec<u8>>,
}

impl Zone {
    fn flush(&mut self) {
        self.durable = self.data.len();
        self.before_reset = None;
    }

    fn reset(&mut self) {
        let mut old = std::mem::take(&mut self.data);
        old.truncate(self.durable);
        self.before_reset.get_or_insert(old);
        self.durable = 0;
    }

    /// Changes with no flush are lost, or a first part of them stays.
    fn power_loss(&mut self, rng: &mut Rng) {
        match self.before_reset.take() {
            Some(old) if rng.below(2) == 0 => self.data = old,
            _ => {
                let more = (self.data.len() - self.durable) as u64;
                let keep = self.durable + rng.below(more + 1) as usize;
                self.data.truncate(keep);
            }
        }
        self.durable = self.data.len();
    }
}

struct Command {
    id: CmdId,
    op: DevOp,
    set: RangeSet,
    params: Vec<u8>,
    /// The end of a command that does not run.
    refused: Option<CmdStatus>,
    knob: Knob,
}

struct State {
    rng: Rng,
    slm: Vec<u8>,
    zones: Vec<Zone>,
    active: HashSet<DevOp>,
    sets: HashMap<u32, Vec<SlmRange>>,
    last_set: u32,
    queue: Vec<Command>,
    last_cmd: u64,
    knobs: HashMap<DevOp, Knob>,
    counters: DeviceCounters,
}

/// A device in memory.
pub struct DeviceMock {
    info: DeviceInfo,
    state: Mutex<State>,
}

impl DeviceMock {
    /// An empty device. The seed decides the order of the completions, what
    /// a power loss keeps and how a wrong result is wrong.
    pub fn new(info: DeviceInfo, seed: u64) -> DeviceMock {
        DeviceMock {
            info,
            state: Mutex::new(State {
                rng: Rng::new(seed),
                slm: vec![0; info.slm_bytes as usize],
                zones: (0..info.zones).map(|_| Zone::default()).collect(),
                active: HashSet::new(),
                sets: HashMap::new(),
                last_set: 0,
                queue: Vec::new(),
                last_cmd: 0,
                knobs: HashMap::new(),
                counters: DeviceCounters::default(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn transfer(&self, len: usize, op: &'static str) -> Result<()> {
        if len as u64 > self.info.max_transfer_bytes {
            return Err(over_limit(op));
        }
        Ok(())
    }
}

impl State {
    fn zone(&mut self, zone: u32, op: &'static str) -> Result<&mut Zone> {
        let z = self.zones.get_mut(zone as usize);
        z.ok_or_else(|| bad_address(op))
    }

    fn append(&mut self, room: u64, zone: u32, data: &[u8], op: &'static str) -> Result<u64> {
        let z = self.zone(zone, op)?;
        let at = z.data.len() as u64;
        if at + data.len() as u64 > room {
            return Err(StoreError::new(ErrorKind::NoSpace, op));
        }
        z.data.extend_from_slice(data);
        Ok(at)
    }

    /// Runs a command that was not refused.
    fn run(&mut self, info: &DeviceInfo, c: &Command) -> std::result::Result<u64, CmdStatus> {
        if c.knob == Knob::Fail {
            return Err(CmdStatus::ProgramFailed);
        }
        if c.op == DevOp::CompactCopy {
            return self.compact(info, c);
        }
        // The set is in use since `submit`, so it is there.
        let (last, input) = self.sets[&c.set.0].split_last().unwrap();
        let place = |r: &SlmRange| r.off as usize..(r.off + r.len) as usize;
        let input: Vec<&[u8]> = input.iter().map(|r| &self.slm[place(r)]).collect();
        let last = place(last);
        let mut out = self.slm[last.clone()].to_vec();
        let mut result = programs::run(c.op, &input, &mut out, &c.params)?;
        if c.knob == Knob::Wrong {
            result = programs::lie(c.op, &mut self.rng, &input, &mut out, &c.params, result);
        }
        self.slm[last].copy_from_slice(&out);
        Ok(result)
    }

    /// CompactCopy: all ranges or none.
    fn compact(&mut self, info: &DeviceInfo, c: &Command) -> std::result::Result<u64, CmdStatus> {
        let Some((target, list)) = c.params.split_at_checked(4) else {
            return Err(CmdStatus::ProgramFailed);
        };
        let target = programs::u32_at(target, 0) as usize;
        if target >= self.zones.len() || !list.len().is_multiple_of(16) {
            return Err(CmdStatus::ProgramFailed);
        }
        let mut parts = Vec::new();
        let mut total = 0;
        for r in list.as_chunks::<16>().0 {
            let zone = programs::u32_at(r, 0) as usize;
            let off = u64::from_le_bytes(r[4..12].try_into().unwrap());
            let len = u64::from(programs::u32_at(r, 12));
            let z = self.zones.get(zone);
            let range = z.and_then(|z| span(off, len, z.data.len()));
            parts.push((zone, range.ok_or(CmdStatus::InvalidRange)?));
            total += len;
        }
        let at = self.zones[target].data.len();
        if at as u64 + total > info.zone_bytes {
            return Err(CmdStatus::ProgramFailed);
        }
        for (zone, range) in parts {
            let part = self.zones[zone].data[range].to_vec();
            self.zones[target].data.extend_from_slice(&part);
        }
        self.counters.internal += total;
        let copied = &mut self.zones[target].data[at..];
        let mut result = at as u64;
        if c.knob == Knob::Wrong && !programs::flip(&mut self.rng, copied) {
            result += 1;
        }
        Ok(result)
    }
}

impl Device for DeviceMock {
    fn info(&self) -> DeviceInfo {
        self.info
    }

    fn programs(&self) -> Vec<DevOp> {
        PROGRAMS.to_vec()
    }

    fn activate(&self, op: DevOp, on: bool) -> Result<CmdStatus> {
        let mut s = self.lock();
        if on {
            if !s.active.contains(&op) && s.active.len() >= self.info.max_active as usize {
                return Ok(CmdStatus::Refused);
            }
            s.active.insert(op);
        } else {
            if s.queue.iter().any(|c| c.op == op && c.refused.is_none()) {
                return Ok(CmdStatus::InUse);
            }
            s.active.remove(&op);
        }
        Ok(CmdStatus::Ok)
    }

    fn zone_append(&self, zone: u32, data: &[u8]) -> Result<u64> {
        let op = "device.zone_append";
        self.transfer(data.len(), op)?;
        let mut s = self.lock();
        let at = s.append(self.info.zone_bytes, zone, data, op)?;
        s.counters.host_to_device += data.len() as u64;
        Ok(at)
    }

    fn zone_read(&self, zone: u32, off: u64, buf: &mut [u8]) -> Result<()> {
        let op = "device.zone_read";
        self.transfer(buf.len(), op)?;
        let mut s = self.lock();
        let z = s.zone(zone, op)?;
        let from = span(off, buf.len() as u64, z.data.len());
        buf.copy_from_slice(&z.data[from.ok_or_else(|| bad_address(op))?]);
        s.counters.device_to_host += buf.len() as u64;
        Ok(())
    }

    fn zone_reset(&self, zone: u32) -> Result<()> {
        self.lock().zone(zone, "device.zone_reset")?.reset();
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        self.lock().zones.iter_mut().for_each(Zone::flush);
        Ok(())
    }

    fn slm_write(&self, off: u64, data: &[u8]) -> Result<()> {
        let op = "device.slm_write";
        self.transfer(data.len(), op)?;
        let mut s = self.lock();
        let to = span(off, data.len() as u64, s.slm.len());
        s.slm[to.ok_or_else(|| bad_address(op))?].copy_from_slice(data);
        s.counters.host_to_device += data.len() as u64;
        Ok(())
    }

    fn slm_read(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        let op = "device.slm_read";
        self.transfer(buf.len(), op)?;
        let mut s = self.lock();
        let from = span(off, buf.len() as u64, s.slm.len());
        buf.copy_from_slice(&s.slm[from.ok_or_else(|| bad_address(op))?]);
        s.counters.device_to_host += buf.len() as u64;
        Ok(())
    }

    fn copy_zone_to_slm(&self, zone: u32, off: u64, to: SlmRange) -> Result<()> {
        let bad = || bad_address("device.copy_zone_to_slm");
        let mut guard = self.lock();
        let s = &mut *guard;
        let z = s.zones.get(zone as usize).ok_or_else(bad)?;
        let from = span(off, to.len, z.data.len()).ok_or_else(bad)?;
        let into = span(to.off, to.len, s.slm.len()).ok_or_else(bad)?;
        s.slm[into].copy_from_slice(&z.data[from]);
        s.counters.internal += to.len;
        Ok(())
    }

    fn copy_slm_to_zone(&self, from: SlmRange, zone: u32) -> Result<u64> {
        let op = "device.copy_slm_to_zone";
        let mut s = self.lock();
        let range = span(from.off, from.len, s.slm.len()).ok_or_else(|| bad_address(op))?;
        let data = s.slm[range].to_vec();
        let at = s.append(self.info.zone_bytes, zone, &data, op)?;
        s.counters.internal += from.len;
        Ok(at)
    }

    fn make_range_set(&self, ranges: &[SlmRange]) -> Result<RangeSet> {
        let op = "device.make_range_set";
        let mut s = self.lock();
        if ranges.len() > self.info.max_ranges as usize
            || s.sets.len() >= self.info.max_range_sets as usize
        {
            return Err(over_limit(op));
        }
        for r in ranges {
            span(r.off, r.len, s.slm.len()).ok_or_else(|| bad_address(op))?;
        }
        s.last_set += 1;
        let set = s.last_set;
        s.sets.insert(set, ranges.to_vec());
        Ok(RangeSet(set))
    }

    fn drop_range_set(&self, set: RangeSet) -> Result<CmdStatus> {
        let mut s = self.lock();
        if s.queue.iter().any(|c| c.set == set && c.refused.is_none()) {
            return Ok(CmdStatus::InUse);
        }
        Ok(match s.sets.remove(&set.0) {
            Some(_) => CmdStatus::Ok,
            None => CmdStatus::InvalidRange,
        })
    }

    fn submit(&self, op: DevOp, set: RangeSet, params: &[u8]) -> Result<CmdId> {
        let mut s = self.lock();
        s.counters.commands += 1;
        s.last_cmd += 1;
        let id = CmdId(s.last_cmd);
        let knob = s.knobs.get(&op).copied().unwrap_or(Knob::Normal);
        let fits = params.len() <= self.info.max_param_bytes as usize;
        let refused = if !fits {
            Some(CmdStatus::Refused)
        } else if !s.active.contains(&op) {
            Some(CmdStatus::NotActive)
        } else if s.sets.get(&set.0).map(Vec::len) != Some(programs::ranges(op)) {
            Some(CmdStatus::InvalidRange)
        } else {
            match knob {
                Knob::Refuse => Some(CmdStatus::Refused),
                Knob::Busy => Some(CmdStatus::Busy),
                Knob::Normal | Knob::Fail | Knob::Wrong | Knob::LostCompletion => None,
            }
        };
        let params = if fits { params.to_vec() } else { Vec::new() };
        s.counters.host_to_device += params.len() as u64;
        s.queue.push(Command {
            id,
            op,
            set,
            params,
            refused,
            knob,
        });
        Ok(id)
    }

    fn poll(&self) -> Option<Completion> {
        let mut s = self.lock();
        while !s.queue.is_empty() {
            let n = s.queue.len() as u64;
            let at = s.rng.below(n) as usize;
            let c = s.queue.swap_remove(at);
            let lost = c.knob == Knob::LostCompletion;
            let done = match c.refused {
                Some(status) => Err(status),
                None if lost && s.rng.below(2) == 0 => Ok(0),
                None => s.run(&self.info, &c),
            };
            if !lost {
                let (status, result) = match done {
                    Ok(result) => (CmdStatus::Ok, result),
                    Err(status) => (status, 0),
                };
                return Some(Completion {
                    id: c.id,
                    status,
                    result,
                });
            }
        }
        None
    }

    fn counters(&self) -> DeviceCounters {
        self.lock().counters.clone()
    }

    fn set_knob(&self, op: DevOp, k: Knob) {
        self.lock().knobs.insert(op, k);
    }

    fn power_loss(&self) {
        let mut guard = self.lock();
        let s = &mut *guard;
        s.slm.fill(0);
        s.active.clear();
        s.sets.clear();
        s.queue.clear();
        for z in &mut s.zones {
            z.power_loss(&mut s.rng);
        }
    }
}
