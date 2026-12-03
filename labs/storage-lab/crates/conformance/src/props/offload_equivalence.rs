//! For each op of info().ops the device result is equal to the host result, bit
//! for bit; with no device op every host path works.

use super::common::{Check, Say, all_there, feed, ids, outcome_or_not_run, scan, sorted};
use super::offload::{
    CHUNKS, ONE_CHUNK, Store, chunk, device, exists, get, host_paths, of_gc, verify,
};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Exec, GcReport, ObjId, Op, Session};

pub(crate) const PROPERTY: Property = Property {
    name: "offload_equivalence",
    rule: "For each op of info().ops the device result is equal to the host result, bit for bit; with no device op every host path works",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

/// Asks by the host and by the device, and compares.
fn same<T: PartialEq>(what: &str, ask: impl Fn(Exec) -> Check<T>) -> Check {
    if ask(Exec::Host)? != ask(Exec::Device)? {
        return Err(format!(
            "{what}: the device result is not the one of the host"
        ));
    }
    Ok(())
}

/// A GC on a new store. Gives its report and the ids that are left.
fn swept(lab: &Lab, model: CrashModel, seed: u64, via: Exec) -> Check<(GcReport, Vec<ObjId>)> {
    let store = Store::new(lab, model, seed, false)?;
    let s = &*store.s;
    let t = s.gc_begin().say("gc_begin")?;
    feed(s, t, &ids(&store.live)).say("gc_feed")?;
    let before = commands(&store)?;
    let report = s.gc_finish(t, via).say("gc_finish")?;
    if via == Exec::Device && commands(&store)? == before {
        return Err("gc_finish: the device got no command".into());
    }
    let left = sorted(scan(s, 100)?);
    if left != sorted(ids(&store.live)) {
        return Err(format!("gc_finish by {via:?} did not leave the live set"));
    }
    all_there(s, &store.live, "live after the GC")?;
    Ok((report, left))
}

fn commands(store: &Store) -> Check<u64> {
    Ok(device(&store.world)?.counters().commands)
}

/// One operation that is in `info().ops`.
fn compare(store: &Store, op: Op) -> Check {
    let s = &*store.s;
    let before = commands(store)?;
    match op {
        Op::Verify => same("verify", |via| verify(s, &store.ask, via))?,
        Op::Exists => same("exists", |via| exists(s, &store.ask, via))?,
        Op::Decompress => {
            let (ids, _) = store.readable();
            same("get", |via| get(s, &ids, via))?;
        }
        Op::Chunk => {
            for len in [0, 10, ONE_CHUNK, CHUNKS] {
                same("chunk", |via| chunk(s, len, via))?;
            }
        }
        Op::Sweep | Op::Compact => return Ok(()),
    }
    if commands(store)? == before {
        return Err(format!("{op:?}: the device got no command"));
    }
    Ok(())
}

/// One operation that is not in `info().ops`.
fn refused(store: &Store, op: Op) -> Check {
    let s: &dyn Session = &*store.s;
    let ids = &store.ask[..1];
    let via = Exec::Device;
    let got = match op {
        Op::Verify => s.verify(ids, via, &mut Vec::new()),
        Op::Exists => s.exists(ids, via, &mut Vec::new()),
        Op::Decompress => s.get(ids, via, &mut |_, _| Ok(())),
        Op::Chunk => {
            let p = lab_facade::ChunkParams {
                min: 4096,
                avg: 8192,
                max: 32768,
            };
            s.chunk(b"data", p, via, &mut Vec::new())
        }
        Op::Sweep | Op::Compact => {
            let t = s.gc_begin().say("gc_begin")?;
            feed(s, t, &super::common::ids(&store.live)).say("gc_feed")?;
            s.gc_finish(t, via).map(drop)
        }
    };
    match got {
        Err(e) if e.kind == ErrorKind::Unsupported => Ok(()),
        Err(e) => Err(format!("{op:?} is not offered, but it gave {e}")),
        Ok(()) => Err(format!("{op:?} is not offered, but it worked")),
    }
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    if lab.new_world(model).device().is_none() {
        return Ok(Some("the world has no device".into()));
    }
    let seeds = match lab.scale {
        Scale::Small => 3,
        Scale::Full => 50,
    };
    for seed in 1..=seeds {
        let store = Store::new(lab, model, seed, true)?;
        host_paths(&store)?;
        let ops = store.s.info().ops;
        for op in Op::ALL {
            if ops.has(op) {
                compare(&store, op)?;
            } else if !of_gc(op) || !ops.iter().any(of_gc) {
                refused(&store, op)?;
            }
        }
        let by_host = swept(lab, model, seed, Exec::Host)?;
        if ops.iter().any(of_gc) && by_host != swept(lab, model, seed, Exec::Device)? {
            return Err("gc_finish: the device result is not the one of the host".into());
        }
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
