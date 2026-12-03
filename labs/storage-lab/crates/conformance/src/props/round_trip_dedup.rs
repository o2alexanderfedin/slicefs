//! What was put can be read. The second put of the same bytes stores no
//! second copy (write_bytes of the Meter).
//!
//! The bytes that a put stores are the growth of `write_bytes` up to the end
//! of a barrier. A second put may write a small record, so the limit is a
//! quarter of the payload.

use super::common::{
    Check, Say, all_there, data, get, head, ids, objects, outcome, put, restart, scan, sorted,
    writer,
};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Exec, ObjId, Session, World, names};

pub(crate) const PROPERTY: Property = Property {
    name: "round_trip_dedup",
    rule: "What was put can be read. The second put of the same bytes stores no second copy (write_bytes of the Meter)",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// The bytes of the large objects. The session can have a lower limit.
const LARGE: usize = 24 << 10;

fn written(world: &dyn World) -> u64 {
    let m = world.meter().snapshot();
    m.get(names::WRITE_BYTES).copied().unwrap_or(0)
}

/// Puts objects and gives the bytes that this wrote.
fn cost(world: &dyn World, s: &dyn Session, objects: &[Vec<u8>]) -> Check<u64> {
    let before = written(world);
    put(s, objects)?;
    s.barrier().say("barrier")?;
    Ok(written(world) - before)
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let large = LARGE.min(s.info().max_object_bytes.saturating_sub(100));
    let mut all = vec![Vec::new(), vec![7], data(1, 17)];
    all.extend(objects(1, 20, large));
    let payload: u64 = all.iter().map(|d| d.len() as u64).sum();
    let no_copy = |what: &str, n: u64| {
        if n > payload / 4 {
            return Err(format!(
                "{what}: the put of {payload} bytes that are there wrote {n} bytes"
            ));
        }
        Ok(())
    };

    let first = cost(&*world, &*s, &all)?;
    if first < payload {
        return Err(format!(
            "the first put of {payload} bytes counted only {first} in write_bytes"
        ));
    }
    all_there(&*s, &all, "after the put")?;
    no_copy("second put", cost(&*world, &*s, &all)?)?;

    // Twice in one batch costs the same as once.
    let once = cost(&*world, &*s, &[data(2, large)])?;
    let new = data(3, large);
    let twice = cost(&*world, &*s, &[new.clone(), new.clone()])?;
    if twice > once + large as u64 / 2 {
        return Err(format!(
            "an object twice in one batch wrote {twice} bytes, one time is {once} bytes"
        ));
    }
    all.extend([data(2, large), new]);

    s.commit(None, &head(1)).say("commit")?;
    drop(s);
    let s = restart(lab, &world)?;
    all_there(&*s, &all, "after a crash")?;
    no_copy("second put by a new session", cost(&*world, &*s, &all)?)?;
    all_there(&*s, &all, "after the second put")?;

    if sorted(scan(&*s, 100)?) != sorted(ids(&all)) {
        return Err("scan does not give each object once".into());
    }
    if get(&*s, &[ObjId::of(b"never put")], Exec::Auto)? != [None] {
        return Err("get gives an object that was never put".into());
    }
    let d = &all[all.len() - 1];
    let Some(mut r) = s.open_reader(&ObjId::of(d)).say("open_reader")? else {
        return Err("open_reader does not find an object".into());
    };
    let mut part = vec![0; d.len() / 2];
    r.read_at(10, &mut part).say("read_at")?;
    if r.len() != d.len() as u64 || part != d[10..10 + part.len()] {
        return Err("a reader gives wrong bytes".into());
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model))
}
