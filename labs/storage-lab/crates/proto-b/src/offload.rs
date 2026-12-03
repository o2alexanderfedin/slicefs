//! The device path: the check of hashes, and nothing else. Design B has its
//! index and its GC on the host, so the other programs have no data of it.
//!
//! The device is never the only one that checks (D6). [`check`] hashes again
//! each object that the device calls bad, and a sample of the good ones, at
//! least one. When one answer is wrong, the host hashes all of them.

use crate::contract::Offload;
use lab_facade::{CmdStatus, DevOp, Device, ObjId, Rng, SlmRange, Verdict, World};
use std::sync::{Arc, Mutex};

/// The bytes of one item in the parameters: the id and the length.
const ITEM: usize = 37;
/// The polls for one command. A command can be lost.
const POLLS: usize = 64;
/// One of so many good answers is checked.
const SAMPLE: u64 = 16;

pub struct DeviceOffload {
    world: Arc<dyn World>,
    ready: bool,
    /// One command at a time, because all of them use the same memory.
    one: Mutex<()>,
}

impl DeviceOffload {
    pub fn new(world: &Arc<dyn World>) -> Self {
        let ready = world.device().is_some_and(|d| {
            d.programs().contains(&DevOp::VerifyHash)
                && matches!(d.activate(DevOp::VerifyHash, true), Ok(CmdStatus::Ok))
        });
        DeviceOffload {
            world: world.clone(),
            ready,
            one: Mutex::default(),
        }
    }
}

impl Offload for DeviceOffload {
    fn can_verify(&self) -> bool {
        self.ready
    }

    fn verify(&self, items: &[(ObjId, &[u8])]) -> Option<Vec<Verdict>> {
        let dev = self.world.device().filter(|_| self.ready)?;
        self.world.meter().add("call.offload_verify", 1);
        let _one = self.one.lock().unwrap();
        let info = dev.info();
        let most_items = info.max_param_bytes as usize / ITEM;
        let mut out = Vec::new();
        let mut rest = items;
        while !rest.is_empty() {
            let mut n = 0;
            let mut bytes = 0;
            while n < rest.len() && n < most_items {
                // The verdicts need one byte per item.
                let more = bytes + rest[n].1.len() as u64;
                if more + n as u64 + 1 > info.slm_bytes {
                    break;
                }
                bytes = more;
                n += 1;
            }
            if n == 0 {
                return None;
            }
            let (now, later) = rest.split_at(n);
            out.extend(one_command(dev, now, bytes)?);
            rest = later;
        }
        Some(out)
    }
}

/// One command. `None` at any end that is not a whole answer.
fn one_command(dev: &dyn Device, items: &[(ObjId, &[u8])], bytes: u64) -> Option<Vec<Verdict>> {
    let mut params = Vec::with_capacity(items.len() * ITEM);
    let mut at = 0;
    for (id, data) in items {
        params.extend(id.0);
        params.extend((data.len() as u32).to_le_bytes());
        for part in data.chunks(dev.info().max_transfer_bytes as usize) {
            dev.slm_write(at, part).ok()?;
            at += part.len() as u64;
        }
    }
    let out = SlmRange {
        off: bytes,
        len: items.len() as u64,
    };
    let set = dev
        .make_range_set(&[SlmRange { off: 0, len: bytes }, out])
        .ok()?;
    let said = run(dev, set, &params, out);
    // A set that stays takes one of a few places.
    let _ = dev.drop_range_set(set);
    let said = said?;
    let mut verdicts = Vec::new();
    for b in &said.1 {
        verdicts.push(match b {
            0 => Verdict::Bad,
            1 => Verdict::Good,
            _ => return None,
        });
    }
    let bad = verdicts.iter().filter(|v| **v == Verdict::Bad).count();
    (said.0 == bad as u64).then_some(verdicts)
}

/// The count of the device and its verdict bytes.
fn run(
    dev: &dyn Device,
    set: lab_facade::RangeSet,
    params: &[u8],
    out: SlmRange,
) -> Option<(u64, Vec<u8>)> {
    let id = dev.submit(DevOp::VerifyHash, set, params).ok()?;
    for _ in 0..POLLS {
        let Some(c) = dev.poll() else { continue };
        if c.id != id {
            continue;
        }
        if c.status != CmdStatus::Ok {
            return None;
        }
        let mut said = vec![0; out.len as usize];
        dev.slm_read(out.off, &mut said).ok()?;
        return Some((c.result, said));
    }
    None
}

/// The verdicts of items, by the device and checked by the host.
pub fn check(dev: &dyn Offload, rng: &mut Rng, items: &[(ObjId, &[u8])]) -> Vec<Verdict> {
    let host = |i: usize| match ObjId::of(items[i].1) == items[i].0 {
        true => Verdict::Good,
        false => Verdict::Bad,
    };
    if let Some(said) = dev.verify(items).filter(|said| said.len() == items.len()) {
        let always = rng.below(items.len() as u64) as usize;
        let mut right = true;
        for (i, v) in said.iter().enumerate() {
            if *v == Verdict::Bad || i == always || rng.below(SAMPLE) == 0 {
                right &= host(i) == *v;
            }
        }
        if right {
            return said;
        }
    }
    (0..items.len()).map(host).collect()
}
