//! What the two offload properties share: a store, the questions to ask, and
//! the right answers.

use super::common::{Check, Got, Say, data, head, ids, objects, put, writer};
use crate::Lab;
use lab_facade::{
    ChunkParams, ChunkRef, CrashModel, DevOp, Device, Exec, ObjId, Op, Session, Space, Verdict,
    World,
};
use std::sync::Arc;

const PARAMS: ChunkParams = ChunkParams {
    min: 4096,
    avg: 8192,
    max: 32768,
};
/// Fewer bytes than the smallest chunk: this is always one chunk.
pub const ONE_CHUNK: usize = 3000;
/// Many chunks.
pub const CHUNKS: usize = 300_000;

/// The program of an operation.
pub fn program(op: Op) -> DevOp {
    match op {
        Op::Verify => DevOp::VerifyHash,
        Op::Sweep => DevOp::GcFilter,
        Op::Compact => DevOp::CompactCopy,
        Op::Exists => DevOp::ExistsBatch,
        Op::Decompress => DevOp::Decompress,
        Op::Chunk => DevOp::Chunk,
    }
}

/// True for the operations that a GC does.
pub fn of_gc(op: Op) -> bool {
    matches!(op, Op::Sweep | Op::Compact)
}

pub fn device(world: &Arc<dyn World>) -> Check<&dyn Device> {
    world.device().ok_or_else(|| "no device".into())
}

/// A store with live, dead and wrong objects.
pub struct Store {
    pub world: Arc<dyn World>,
    pub s: Arc<dyn Session>,
    pub live: Vec<Vec<u8>>,
    pub dead: Vec<Vec<u8>>,
    /// The live objects and two that were never put.
    pub ask: Vec<ObjId>,
    /// The right answers for `ask`.
    pub verdicts: Vec<Verdict>,
    pub there: Vec<bool>,
}

impl Store {
    /// `with_bad`: one live object has a wrong byte, when the world can do
    /// that.
    pub fn new(lab: &Lab, model: CrashModel, seed: u64, with_bad: bool) -> Check<Self> {
        let world = lab.seeded_world(model, seed);
        let s = writer(lab, &world)?;
        let mut live = objects(seed * 10 + 1, 9, 600);
        // Some objects are small when they are compressed.
        live.extend((0..3).map(|i| vec![i as u8; 5000 + i]));
        let dead = objects(seed * 10 + 2, 7, 600);
        for (i, d) in live.iter().enumerate() {
            put(&*s, std::slice::from_ref(d))?;
            put(&*s, &dead[i.min(dead.len() - 1)..=i.min(dead.len() - 1)])?;
        }
        s.commit(None, &head(1)).say("commit")?;
        let mut ask = ids(&live);
        let mut verdicts = vec![Verdict::Good; ask.len()];
        let mut there = vec![true; ask.len()];
        if with_bad && let Some(i) = make_bad(&world, &*s, &ask)? {
            verdicts[i] = Verdict::Bad;
        }
        for i in 0..2 {
            ask.push(ObjId::of(&data(seed * 10 + 3, 50 + i)));
            verdicts.push(Verdict::Missing);
            there.push(false);
        }
        Ok(Store {
            world,
            s,
            live,
            dead,
            ask,
            verdicts,
            there,
        })
    }

    /// The ids with no wrong object, and their bytes.
    pub fn readable(&self) -> (Vec<ObjId>, Vec<Option<Vec<u8>>>) {
        let list = self.ask.iter().zip(&self.verdicts).enumerate();
        list.filter(|(_, (_, v))| **v != Verdict::Bad)
            .map(|(i, (id, _))| (*id, self.live.get(i).cloned()))
            .unzip()
    }
}

/// Makes one object wrong and gives its place in `ids`. A byte that makes
/// none wrong, or more than one, gets its old value back.
fn make_bad(world: &Arc<dyn World>, s: &dyn Session, ids: &[ObjId]) -> Check<Option<usize>> {
    let Some(f) = world.faults() else {
        return Ok(None);
    };
    for space in [Space::Blob, Space::Local] {
        for name in f.names(space) {
            for off in [60, 300, 2000] {
                if f.damage(space, &name, off).is_err() {
                    continue;
                }
                let mut out = Vec::new();
                if s.verify(ids, Exec::Host, &mut out).is_ok() {
                    let mut bad = (0..out.len()).filter(|i| out[*i] == Verdict::Bad);
                    if let (Some(i), None) = (bad.next(), bad.next()) {
                        return Ok(Some(i));
                    }
                }
                // The same change twice is no change.
                f.damage(space, &name, off).say("damage")?;
            }
        }
    }
    Ok(None)
}

pub fn verify(s: &dyn Session, ids: &[ObjId], via: Exec) -> Check<Vec<Verdict>> {
    let mut out = Vec::new();
    s.verify(ids, via, &mut out).say("verify")?;
    Ok(out)
}

pub fn exists(s: &dyn Session, ids: &[ObjId], via: Exec) -> Check<Vec<bool>> {
    let mut out = Vec::new();
    s.exists(ids, via, &mut out).say("exists")?;
    Ok(out)
}

pub fn get(s: &dyn Session, ids: &[ObjId], via: Exec) -> Check<Vec<Option<Vec<u8>>>> {
    let mut got = Got::new(ids.len());
    s.get(ids, via, &mut |i, d| got.add(i, d)).say("get")?;
    got.done()
}

pub fn chunk(s: &dyn Session, len: usize, via: Exec) -> Check<Vec<ChunkRef>> {
    let mut out = Vec::new();
    s.chunk(&data(5, len), PARAMS, via, &mut out).say("chunk")?;
    Ok(out)
}

/// The chunks must cover the data, and each id must be the one of its bytes.
pub fn covers(chunks: &[ChunkRef], len: usize) -> Check {
    let d = data(5, len);
    let mut off = 0;
    for c in chunks {
        let end = off + c.len as usize;
        if c.off != off as u64 || end > len || c.id != ObjId::of(&d[off..end]) {
            return Err(format!("chunk: the chunk at {off} is wrong"));
        }
        off = end;
    }
    if off != len {
        return Err("chunk: the chunks do not cover the data".into());
    }
    Ok(())
}

/// Every operation works on the host and gives the right answer. This is
/// also the whole test for a design with no device operation.
pub fn host_paths(store: &Store) -> Check {
    let s = &*store.s;
    for via in [Exec::Host, Exec::Auto] {
        if verify(s, &store.ask, via)? != store.verdicts {
            return Err(format!("verify by {via:?} is wrong"));
        }
        if exists(s, &store.ask, via)? != store.there {
            return Err(format!("exists by {via:?} is wrong"));
        }
        let (ids, bytes) = store.readable();
        if get(s, &ids, via)? != bytes {
            return Err(format!("get by {via:?} is wrong"));
        }
        for len in [0, 10, ONE_CHUNK, CHUNKS] {
            covers(&chunk(s, len, via)?, len)?;
        }
    }
    Ok(())
}
