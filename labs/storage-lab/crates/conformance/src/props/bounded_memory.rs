//! A streamed write of 1 GiB and a read of 256 MiB hold at most 64 MiB of
//! payload in one call and raise the peak RSS by at most 256 MiB (gate G2).
//!
//! Scale::Full is this rule. Scale::Small is a twin on the same code path: 64
//! MiB, 16 MiB, at most 32 MiB in one call, and 64 MiB of RSS. The peak RSS is
//! of the whole process and never goes down. So the result has its full
//! meaning only when nothing ran before it in the process and nothing runs
//! beside it.

use super::common::{Check, Say, head, outcome, writer};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ObjId, Result, SeededSource, Session, Source, WorldSpec, names};
use lab_world::rss::peak_rss_bytes;

pub(crate) const PROPERTY: Property = Property {
    name: "bounded_memory",
    rule: "A streamed write of 1 GiB and a read of 256 MiB hold at most 64 MiB of payload in one call and raise the peak RSS by at most 256 MiB (gate G2)",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const MIB: u64 = 1 << 20;
const SEED: u64 = 13;
/// The bytes of one read of the test.
const PIECE: usize = MIB as usize;

struct Limits {
    write: u64,
    read: u64,
    one_call: u64,
    rss: u64,
}

fn limits(scale: Scale) -> Limits {
    let [write, read, one_call, rss] = match scale {
        Scale::Small => [64, 16, 32, 64],
        Scale::Full => [1024, 256, 64, 256],
    };
    Limits {
        write: write * MIB,
        read: read * MIB,
        one_call: one_call * MIB,
        rss: rss * MIB,
    }
}

/// A source that notes the largest read.
struct Watched {
    source: SeededSource,
    largest: u64,
}

impl Source for Watched {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<()> {
        self.largest = self.largest.max(buf.len() as u64);
        self.source.read_at(off, buf)
    }
}

/// Reads the middle of the stream and compares it.
fn read_back(s: &dyn Session, root: ObjId, l: &Limits) -> Check {
    let r = lab_facade::StreamRef { root, len: l.write };
    let mut got = vec![0; PIECE];
    let mut want = vec![0; PIECE];
    let mut source = SeededSource::new(SEED, l.write);
    let start = (l.write - l.read) / 2;
    for off in (start..start + l.read).step_by(PIECE) {
        let n = s.read_stream(&r, off, &mut got).say("read_stream")?;
        source.read_at(off, &mut want).say("source")?;
        if n != PIECE || got != want {
            return Err(format!("the stream is wrong at offset {off}"));
        }
    }
    Ok(())
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    let l = limits(lab.scale);
    let before = peak_rss_bytes();
    let world = (lab.world)(&WorldSpec {
        model,
        payload_on_disk: true,
        seed: SEED,
    });
    let s = writer(lab, &world)?;
    let mut source = Watched {
        source: SeededSource::new(SEED, l.write),
        largest: 0,
    };
    let r = s.write_stream(&mut source).say("write_stream")?;
    if r.len != l.write {
        return Err(format!("the stream has {} bytes", r.len));
    }
    s.commit(None, &head(1)).say("commit")?;
    // A new session holds nothing from the write.
    drop(s);
    world.crash();
    let s = writer(lab, &world)?;
    read_back(&*s, r.root, &l)?;

    let rose = peak_rss_bytes() - before;
    let m = world.meter().snapshot();
    let one_call = m
        .get(names::MAX_CALL_BYTES)
        .copied()
        .unwrap_or(0)
        .max(source.largest);
    println!("bounded_memory {model:?}: {one_call} B in one call, peak RSS + {rose} B");
    if m.get(names::WRITE_BYTES).copied().unwrap_or(0) < l.write {
        return Err("write_bytes of the Meter does not have the whole stream".into());
    }
    if rose > l.rss {
        return Err(format!(
            "the peak RSS rose by {rose} B, the limit is {} B",
            l.rss
        ));
    }
    if one_call > l.one_call {
        return Err(format!(
            "one call had {one_call} B, the limit is {} B",
            l.one_call
        ));
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model))
}
