//! With each op set to Refuse, Fail, Wrong, Busy or LostCompletion the operation
//! ends right, or the wrong result is found before any removal (gate G5).
//!
//! What "right" means here:
//!
//! - With any knob but Wrong, each answer is the one of the host.
//! - With Wrong, a GC removes no live object, and `get` gives no wrong bytes.
//!   An error is right too, because then the lie was found.
//! - With Wrong, the host may check a sample only (D6). A sample has one item
//!   at least. So an answer for one item must be right, and an answer for many
//!   items must be safe: the chunks cover the data and have the right ids.
//!
//! A design with no op passes when every host path works (the rule of N4).

use super::common::{Check, Say, all_go, all_there, feed, gc, ids, outcome_or_not_run};
use super::offload::{
    CHUNKS, ONE_CHUNK, Store, chunk, covers, device, exists, get, host_paths, of_gc, program,
    verify,
};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, Exec, Knob, Op};

pub(crate) const PROPERTY: Property = Property {
    name: "offload_refusal",
    rule: "With each op set to Refuse, Fail, Wrong, Busy or LostCompletion the operation ends right, or the wrong result is found before any removal (gate G5)",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

const KNOBS: [Knob; 5] = [
    Knob::Wrong,
    Knob::Refuse,
    Knob::Fail,
    Knob::Busy,
    Knob::LostCompletion,
];

/// The answer must be the right one. With Wrong an error is fine.
fn right<T: PartialEq>(what: &str, knob: Knob, got: Check<T>, want: &T) -> Check {
    match got {
        Ok(got) if got == *want => Ok(()),
        Ok(_) => Err(format!("{what} gave a wrong answer")),
        Err(_) if knob == Knob::Wrong => Ok(()),
        Err(e) => Err(e),
    }
}

/// Every answer that does not change the store.
fn answers(store: &Store, op: Op, knob: Knob) -> Check {
    let s = &*store.s;
    // `Auto` may use the device too.
    for via in [Exec::Device, Exec::Auto] {
        match op {
            Op::Verify => {
                for (i, id) in store.ask.iter().enumerate() {
                    let want = vec![store.verdicts[i]];
                    right("verify of one", knob, verify(s, &[*id], via), &want)?;
                }
                if knob != Knob::Wrong {
                    right("verify", knob, verify(s, &store.ask, via), &store.verdicts)?;
                }
            }
            Op::Exists => {
                for (i, id) in store.ask.iter().enumerate() {
                    let want = vec![store.there[i]];
                    right("exists of one", knob, exists(s, &[*id], via), &want)?;
                }
                if knob != Knob::Wrong {
                    right("exists", knob, exists(s, &store.ask, via), &store.there)?;
                }
            }
            Op::Decompress => {
                let (ids, bytes) = store.readable();
                right("get", knob, get(s, &ids, via), &bytes)?;
            }
            Op::Chunk => {
                let one = chunk(s, ONE_CHUNK, Exec::Host)?;
                right("chunk of one", knob, chunk(s, ONE_CHUNK, via), &one)?;
                match chunk(s, CHUNKS, via) {
                    Ok(many) if knob == Knob::Wrong => covers(&many, CHUNKS)?,
                    many => {
                        let want = chunk(s, CHUNKS, Exec::Host)?;
                        right("chunk", knob, many, &want)?;
                    }
                }
            }
            Op::Sweep | Op::Compact => {}
        }
    }
    Ok(())
}

/// A GC by the device.
fn removal(store: &Store, knob: Knob, group: &[Op]) -> Check {
    let s = &*store.s;
    let t = s.gc_begin().say("gc_begin")?;
    feed(s, t, &ids(&store.live)).say("gc_feed")?;
    if let Err(e) = s.gc_finish(t, Exec::Device) {
        if knob != Knob::Wrong {
            return Err(format!("gc_finish: {e}"));
        }
        // The lie was found, and the ticket stays good.
        s.gc_finish(t, Exec::Host).say("gc_finish by the host")?;
    }
    all_there(s, &store.live, "live after a GC")?;
    if knob != Knob::Wrong {
        all_go(s, &ids(&store.live), &store.dead, "dead")?;
    }
    for op in group {
        device(&store.world)?.set_knob(program(*op), Knob::Normal);
    }
    gc(s, &ids(&store.live))?;
    let live = ids(&store.live);
    all_go(s, &live, &store.dead, "dead after the next GC")?;
    all_there(s, &store.live, "live after the next GC")
}

/// One group of operations with one knob.
fn one(lab: &Lab, model: CrashModel, seed: u64, group: &[Op], knob: Knob) -> Check {
    let gc_too = group.iter().any(|op| of_gc(*op));
    for for_gc in [true, false] {
        if for_gc && !gc_too {
            continue;
        }
        let store = Store::new(lab, model, seed, !for_gc)?;
        let dev = device(&store.world)?;
        for op in group {
            dev.set_knob(program(*op), knob);
        }
        let before = dev.counters().commands;
        if for_gc {
            removal(&store, knob, group)?;
        } else {
            for op in group {
                answers(&store, *op, knob)?;
            }
        }
        let asked = for_gc || group.iter().any(|op| !of_gc(*op));
        if asked && dev.counters().commands == before {
            return Err("the device got no command".into());
        }
    }
    Ok(())
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    if lab.new_world(model).device().is_none() {
        return Ok(Some("the world has no device".into()));
    }
    let store = Store::new(lab, model, 1, true)?;
    host_paths(&store)?;
    let ops: Vec<Op> = store.s.info().ops.iter().collect();
    let mut groups: Vec<Vec<Op>> = ops.iter().map(|op| vec![*op]).collect();
    if ops.len() > 1 {
        groups.push(ops);
    }
    let seeds = match lab.scale {
        Scale::Small => 2,
        Scale::Full => 50,
    };
    for knob in KNOBS {
        for group in &groups {
            for seed in 1..=seeds {
                one(lab, model, seed, group, knob)
                    .map_err(|e| format!("{knob:?} for {group:?}, seed {seed}: {e}"))?;
            }
        }
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
