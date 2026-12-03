//! Work that a device can do. Each call is a request and a response: copy
//! in, run one program, copy out. `None` means that the device gave no
//! result, and then the host does the work.
//!
//! A device result is never the only check (D6). This file gives what the
//! device said. The engine checks a seeded sample of it, and it checks each
//! id that the device calls dead.

use crate::pack::{ID, u32_at};
use lab_facade::{
    ChunkParams, ChunkRef, CmdStatus, DevOp, Device, ObjId, Op, OpSet, Result, Rng, SlmRange, World,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const PROGRAMS: [(Op, DevOp); 5] = [
    (Op::Verify, DevOp::VerifyHash),
    (Op::Sweep, DevOp::GcFilter),
    (Op::Exists, DevOp::ExistsBatch),
    (Op::Decompress, DevOp::Decompress),
    (Op::Chunk, DevOp::Chunk),
];
/// The completions to look at for one command. A command can be lost.
const POLLS: usize = 100;

/// The device of one session.
pub struct Offload {
    world: Arc<dyn World>,
    ops: OpSet,
    /// The commands use the same device memory, so they run one by one.
    turn: Mutex<()>,
    samples: AtomicU64,
}

impl Offload {
    /// With no device there are no operations.
    pub fn none(world: &Arc<dyn World>) -> Self {
        Offload {
            world: world.clone(),
            ops: OpSet::default(),
            turn: Mutex::new(()),
            samples: AtomicU64::new(0),
        }
    }

    /// Makes the programs active.
    pub fn new(world: &Arc<dyn World>) -> Self {
        let mut o = Offload::none(world);
        if let Some(dev) = world.device() {
            let there = dev.programs();
            for (op, program) in PROGRAMS {
                if there.contains(&program)
                    && matches!(dev.activate(program, true), Ok(CmdStatus::Ok))
                {
                    o.ops = o.ops.with(op);
                }
            }
        }
        o
    }

    pub fn ops(&self) -> OpSet {
        self.ops
    }

    /// Items to check on the host: one of eight, and at least one.
    pub fn sample(&self, n: usize) -> Vec<usize> {
        let mut rng = Rng::new(self.samples.fetch_add(1, Ordering::Relaxed));
        (0..n.div_ceil(8))
            .map(|_| rng.below(n as u64) as usize)
            .collect()
    }

    fn run(
        &self,
        program: DevOp,
        input: &[&[u8]],
        out: usize,
        params: &[u8],
    ) -> Option<(u64, Vec<u8>)> {
        let dev = self.world.device()?;
        let info = dev.info();
        let _turn = self.turn.lock().unwrap();
        let bytes = input.iter().map(|d| d.len()).sum::<usize>() + out;
        if bytes as u64 > info.slm_bytes || params.len() > info.max_param_bytes as usize {
            return None;
        }
        let mut ranges = Vec::new();
        let mut off = 0;
        for d in input {
            let range = SlmRange {
                off,
                len: d.len() as u64,
            };
            pieces(range, info.max_transfer_bytes, |at, r| {
                dev.slm_write(at, &d[r])
            })
            .ok()?;
            off += range.len;
            ranges.push(range);
        }
        let result = SlmRange {
            off,
            len: out as u64,
        };
        ranges.push(result);
        let set = dev.make_range_set(&ranges).ok()?;
        let status = self.command(dev, program, set, params);
        let _ = dev.drop_range_set(set);
        let n = status?;
        let mut data = vec![0; out];
        pieces(result, info.max_transfer_bytes, |at, r| {
            dev.slm_read(at, &mut data[r])
        })
        .ok()?;
        Some((n, data))
    }

    /// Runs one command to its end. A completion of an older command that
    /// was given up is skipped.
    fn command(
        &self,
        dev: &dyn Device,
        program: DevOp,
        set: lab_facade::RangeSet,
        params: &[u8],
    ) -> Option<u64> {
        let id = dev.submit(program, set, params).ok()?;
        for _ in 0..POLLS {
            // With no command left, this one was lost.
            let c = dev.poll()?;
            if c.id == id {
                return (c.status == CmdStatus::Ok).then_some(c.result);
            }
        }
        None
    }

    /// The bytes of a frame.
    pub fn decompress(&self, frame: &[u8], raw: usize) -> Option<Vec<u8>> {
        let (n, mut out) = self.run(DevOp::Decompress, &[frame], raw, &[])?;
        if n as usize > out.len() {
            return None;
        }
        out.truncate(n as usize);
        Some(out)
    }

    /// For each object, if its bytes match its id.
    pub fn verify(&self, objects: &[(ObjId, Vec<u8>)]) -> Option<Vec<bool>> {
        let max = self.world.device()?.info().max_param_bytes as usize / (ID + 4);
        let mut good = Vec::new();
        for part in objects.chunks(max.max(1)) {
            let mut params = Vec::new();
            let mut data = Vec::new();
            for (id, d) in part {
                params.extend_from_slice(&id.0);
                params.extend_from_slice(&(d.len() as u32).to_le_bytes());
                data.extend_from_slice(d);
            }
            let (_, out) = self.run(DevOp::VerifyHash, &[&data], part.len(), &params)?;
            good.extend(out.iter().map(|b| *b == 1));
        }
        Some(good)
    }

    /// For each id of a sorted table, if the sorted live list does not have
    /// it.
    pub fn dead(&self, table: &[ObjId], live: &[ObjId]) -> Option<Vec<bool>> {
        self.lists(DevOp::GcFilter, table, live, table.len())
    }

    /// For each asked id, if the sorted table has it.
    pub fn exists(&self, table: &[ObjId], ask: &[ObjId]) -> Option<Vec<bool>> {
        self.lists(DevOp::ExistsBatch, table, ask, ask.len())
    }

    fn lists(&self, program: DevOp, a: &[ObjId], b: &[ObjId], bits: usize) -> Option<Vec<bool>> {
        let bytes = |ids: &[ObjId]| ids.iter().flat_map(|id| id.0).collect::<Vec<u8>>();
        let mut params = (a.len() as u32).to_le_bytes().to_vec();
        params.extend_from_slice(&(b.len() as u32).to_le_bytes());
        let input: [&[u8]; 2] = [&bytes(a), &bytes(b)];
        let (_, out) = self.run(program, &input, bits.div_ceil(8), &params)?;
        Some((0..bits).map(|i| out[i / 8] >> (i % 8) & 1 == 1).collect())
    }

    /// The chunks of data. They cover it with no gap.
    pub fn cut(&self, data: &[u8], p: ChunkParams) -> Option<Vec<ChunkRef>> {
        const ITEM: usize = 4 + ID;
        if data.is_empty() {
            return None;
        }
        // Only the last chunk can be shorter than the least size.
        let most = data.len() / p.min as usize + 1;
        let mut params = Vec::new();
        for n in [p.min, p.avg, p.max] {
            params.extend_from_slice(&n.to_le_bytes());
        }
        let (n, out) = self.run(DevOp::Chunk, &[data], most * ITEM, &params)?;
        let mut chunks = Vec::new();
        let mut off = 0;
        for item in out.as_chunks::<ITEM>().0.get(..n as usize)? {
            let len = u32_at(item, 0);
            chunks.push(ChunkRef {
                off,
                len,
                id: ObjId(item[4..].try_into().ok()?),
            });
            off += u64::from(len);
        }
        (off == data.len() as u64).then_some(chunks)
    }
}

/// Calls `f` for pieces of at most `max` bytes: the device offset, and the
/// place in the buffer of the host.
fn pieces(
    r: SlmRange,
    max: u64,
    mut f: impl FnMut(u64, std::ops::Range<usize>) -> Result<()>,
) -> Result<()> {
    let mut at = 0;
    while at < r.len {
        let n = max.min(r.len - at);
        f(r.off + at, at as usize..(at + n) as usize)?;
        at += n;
    }
    Ok(())
}
