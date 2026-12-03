//! The device path. Each function copies its input to the device memory, runs
//! one program of the facade table and reads the result. `None` means that
//! the device gave no result, so the caller uses the host.
//!
//! The device is never the only one that checks (D6). The functions of this
//! file give what the device said. The callers check all ids before a
//! removal, and a seeded sample of the rest.

use lab_facade::{
    ChunkParams, ChunkRef, CmdStatus, DevOp, Device, ObjId, Op, OpSet, Rng, SlmRange,
};
use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};

const ID: usize = 33;
/// The polls for one command. A command can be lost.
const POLLS: usize = 64;

/// The operations of the stub and the program of each one.
const OPS: [(Op, DevOp); 5] = [
    (Op::Verify, DevOp::VerifyHash),
    (Op::Sweep, DevOp::GcFilter),
    (Op::Exists, DevOp::ExistsBatch),
    (Op::Decompress, DevOp::Decompress),
    (Op::Chunk, DevOp::Chunk),
];

/// The use of the device by one session.
#[derive(Default)]
pub(crate) struct DevicePath {
    pub ops: OpSet,
    /// One command at a time, because all of them use the same memory.
    one: Mutex<()>,
}

impl DevicePath {
    /// Makes the programs active. A program that does not become active is
    /// not offered.
    pub fn open(dev: Option<&dyn Device>) -> Self {
        let mut ops = OpSet::default();
        if let Some(dev) = dev {
            let programs = dev.programs();
            for (op, program) in OPS {
                if programs.contains(&program)
                    && matches!(dev.activate(program, true), Ok(CmdStatus::Ok))
                {
                    ops = ops.with(op);
                }
            }
        }
        DevicePath {
            ops,
            one: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.one.lock().unwrap()
    }

    /// Runs a program. Gives its result and the output bytes.
    fn run(
        &self,
        dev: &dyn Device,
        op: DevOp,
        input: &[&[u8]],
        out: usize,
        params: &[u8],
    ) -> Option<(u64, Vec<u8>)> {
        let _one = self.lock();
        let info = dev.info();
        let total: u64 = input.iter().map(|d| d.len() as u64).sum::<u64>() + out as u64;
        if total > info.slm_bytes || params.len() > info.max_param_bytes as usize {
            return None;
        }
        let mut ranges = Vec::new();
        let mut off = 0;
        for d in input {
            for (k, part) in d.chunks(info.max_transfer_bytes as usize).enumerate() {
                let at = off + k as u64 * info.max_transfer_bytes;
                dev.slm_write(at, part).ok()?;
            }
            let len = d.len() as u64;
            ranges.push(SlmRange { off, len });
            off += len;
        }
        ranges.push(SlmRange {
            off,
            len: out as u64,
        });
        let set = dev.make_range_set(&ranges).ok()?;
        let end = dev.submit(op, set, params).ok().and_then(|id| {
            // A completion of an older command that was given up is skipped.
            (0..POLLS)
                .filter_map(|_| dev.poll())
                .find(|c| c.id == id)
                .filter(|c| c.status == CmdStatus::Ok)
        });
        let _ = dev.drop_range_set(set);
        let result = end?.result;
        let mut bytes = vec![0; out];
        for (k, part) in bytes
            .chunks_mut(info.max_transfer_bytes as usize)
            .enumerate()
        {
            let at = off + k as u64 * info.max_transfer_bytes;
            dev.slm_read(at, part).ok()?;
        }
        Some((result, bytes))
    }

    /// The object of a frame.
    pub fn decompress(&self, dev: &dyn Device, frame: &[u8], most: usize) -> Option<Vec<u8>> {
        let (n, mut out) = self.run(dev, DevOp::Decompress, &[frame], most, &[])?;
        out.get(..n as usize)?;
        out.truncate(n as usize);
        Some(out)
    }

    /// Tells for each object if its bytes match its id.
    pub fn verify(&self, dev: &dyn Device, objects: &[(ObjId, Vec<u8>)]) -> Option<Vec<bool>> {
        let mut params = Vec::new();
        let mut data = Vec::new();
        for (id, d) in objects {
            params.extend_from_slice(&id.0);
            params.extend_from_slice(&(d.len() as u32).to_le_bytes());
            data.extend_from_slice(d);
        }
        let (_, out) = self.run(dev, DevOp::VerifyHash, &[&data], objects.len(), &params)?;
        Some(out.iter().map(|b| *b == 1).collect())
    }

    /// Tells for each id of `table`, which ascends, if it is in `live`, which
    /// ascends too.
    pub fn live(&self, dev: &dyn Device, table: &[ObjId], live: &[ObjId]) -> Option<Vec<bool>> {
        let dead = self.two_lists(dev, DevOp::GcFilter, table, live, table.len())?;
        Some(dead.iter().map(|d| !d).collect())
    }

    /// Tells for each query if it is in `table`, which ascends.
    pub fn exists(&self, dev: &dyn Device, table: &[ObjId], ask: &[ObjId]) -> Option<Vec<bool>> {
        self.two_lists(dev, DevOp::ExistsBatch, table, ask, ask.len())
    }

    /// Runs a program over two lists of ids and gives its bitmap.
    fn two_lists(
        &self,
        dev: &dyn Device,
        op: DevOp,
        a: &[ObjId],
        b: &[ObjId],
        bits: usize,
    ) -> Option<Vec<bool>> {
        let bytes = |ids: &[ObjId]| ids.iter().flat_map(|id| id.0).collect::<Vec<u8>>();
        let mut params = (a.len() as u32).to_le_bytes().to_vec();
        params.extend_from_slice(&(b.len() as u32).to_le_bytes());
        let input: [&[u8]; 2] = [&bytes(a), &bytes(b)];
        let (_, out) = self.run(dev, op, &input, bits.div_ceil(8), &params)?;
        Some((0..bits).map(|i| out[i / 8] >> (i % 8) & 1 == 1).collect())
    }

    /// Cuts data into chunks. The chunks cover the data with no gap.
    pub fn chunk(&self, dev: &dyn Device, data: &[u8], p: ChunkParams) -> Option<Vec<ChunkRef>> {
        const ITEM: usize = 4 + ID;
        if data.is_empty() {
            return None;
        }
        // Only the last chunk can be shorter than the minimum.
        let most = data.len() / p.min as usize + 1;
        let params: Vec<u8> = [p.min, p.avg, p.max]
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        let (n, out) = self.run(dev, DevOp::Chunk, &[data], most * ITEM, &params)?;
        let mut chunks = Vec::new();
        let mut off = 0;
        for item in out.as_chunks::<ITEM>().0.get(..n as usize)? {
            let (len, id) = item.split_first_chunk::<4>()?;
            let len = u32::from_le_bytes(*len);
            let id = ObjId(id.try_into().ok()?);
            chunks.push(ChunkRef { off, len, id });
            off += u64::from(len);
        }
        (off == data.len() as u64).then_some(chunks)
    }
}

/// The items of `n` that the host checks: one of eight, and at least one.
pub(crate) fn sample(n: usize, seed: u64) -> HashSet<usize> {
    let mut rng = Rng::new(seed);
    (0..n.div_ceil(8))
        .map(|_| rng.below(n as u64) as usize)
        .collect()
}
