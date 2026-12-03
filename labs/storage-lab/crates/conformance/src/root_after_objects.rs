//! After a crash at any step the head is the old one or the new one, and
//! every object of it can be read.

use crate::{Backend, Lab, Outcome, Property};
use lab_facade::{
    Candidate, CrashModel, Exec, HeadRecord, ObjId, OpenMode, Result, Rng, Session, StoreError,
    Version, World, get_all, put_all,
};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "root_after_objects",
    rule: "After a crash at any step the head is the old one or the new one, and every object of it can be read",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    run,
};

/// The rounds of the script; each ends with a commit.
const ROUNDS: usize = 2;
/// The objects of a round.
const OBJECTS: usize = 40;
/// The objects of one put.
const PUT: usize = 10;
/// The puts of a round before its barrier. The later ones, and the root,
/// have no barrier before the commit, so the commit alone must make them
/// durable.
const PUTS_BEFORE_BARRIER: usize = 2;
/// The calls of a round: the puts, the barrier, the put of the root and the
/// commit.
const CALLS: usize = OBJECTS / PUT + 3;

/// A head and the objects that it needs, with their bytes.
struct Want {
    head: HeadRecord,
    objects: Vec<(ObjId, Vec<u8>)>,
}

/// The heads of the script. A later head needs the objects of the earlier
/// ones too.
fn wants() -> Vec<Want> {
    let mut rng = Rng::new(38);
    let mut objects = Vec::new();
    let mut wants = Vec::new();
    for round in 0..ROUNDS {
        for _ in 0..OBJECTS {
            let mut data = vec![0; 1 + rng.below(4096) as usize];
            rng.fill(&mut data);
            objects.push((ObjId::of(&data), data));
        }
        let list: Vec<u8> = objects.iter().flat_map(|(id, _)| id.0).collect();
        let root = ObjId::of(&list);
        objects.push((root, list));
        wants.push(Want {
            head: HeadRecord {
                number: round as u64 + 1,
                root: Some(root),
                payload: format!("round {round}").into_bytes(),
            },
            objects: objects.clone(),
        });
    }
    wants
}

/// What the script got done.
#[derive(Default)]
struct Done {
    /// The heads that a commit published with Ok.
    acked: usize,
    /// The heads that a commit was called for.
    tried: usize,
}

/// Runs the first `calls` calls of the script and stops at the first error.
fn script(s: &dyn Session, wants: &[Want], calls: usize, done: &mut Done) -> Result<()> {
    let mut version: Option<Version> = None;
    let mut ids = Vec::new();
    for call in 0..calls.min(ROUNDS * CALLS) {
        let (round, at) = (call / CALLS, call % CALLS);
        let want = &wants[round];
        // The objects of this round are the last ones; the root is the last.
        let new = &want.objects[want.objects.len() - OBJECTS - 1..];
        let put = |k: usize, ids: &mut Vec<ObjId>| {
            let items: Vec<&[u8]> = new[k * PUT..((k + 1) * PUT).min(OBJECTS)]
                .iter()
                .map(|(_, d)| d.as_slice())
                .collect();
            put_all(s, &items, ids)
        };
        if at < PUTS_BEFORE_BARRIER {
            put(at, &mut ids)?;
        } else if at == PUTS_BEFORE_BARRIER {
            s.barrier()?;
        } else if at < CALLS - 2 {
            put(at - 1, &mut ids)?;
        } else if at == CALLS - 2 {
            put_all(s, &[&new[OBJECTS].1], &mut ids)?;
        } else {
            done.tried = round + 1;
            version = Some(s.commit(version.as_ref(), &want.head)?);
            done.acked = round + 1;
        }
    }
    Ok(())
}

fn text(what: &str, e: &StoreError) -> String {
    format!("{what}: {e}")
}

/// Opens again and checks the head.
fn check(
    c: &dyn Candidate,
    world: &Arc<dyn World>,
    wants: &[Want],
    done: &Done,
) -> std::result::Result<(), String> {
    let s = c
        .open(world, OpenMode::Writer)
        .map_err(|e| text("open after the crash", &e))?;
    let head = s.head().map_err(|e| text("head after the crash", &e))?;
    let number = head.as_ref().map_or(0, |(h, _)| h.number as usize);
    if !(done.acked..=done.tried).contains(&number) {
        return Err(format!(
            "the head is number {number}, but commit {} returned Ok and commit {} was the last one called",
            done.acked, done.tried
        ));
    }
    let Some((head, _)) = head else {
        return Ok(());
    };
    let want = &wants[number - 1];
    if head != want.head {
        return Err(format!("head number {number} is not the one of its commit"));
    }
    let ids: Vec<ObjId> = want.objects.iter().map(|(id, _)| *id).collect();
    let mut seen = vec![false; ids.len()];
    let mut bad = None;
    get_all(&*s, &ids, Exec::Auto, &mut |i, d| {
        seen[i] = true;
        if d != Some(want.objects[i].1.as_slice()) {
            let what = if d.is_some() { "wrong" } else { "missing" };
            bad.get_or_insert(format!("head {number}: object {i} is {what}"));
        }
        Ok(())
    })
    .map_err(|e| text("get after the crash", &e))?;
    if let Some(bad) = bad {
        return Err(bad);
    }
    match seen.iter().position(|s| !s) {
        Some(i) => Err(format!("head {number}: get gave nothing for object {i}")),
        None => Ok(()),
    }
}

/// Runs the script on a new world with a crash at step `step`, or after
/// `calls` calls, and checks. Gives the steps before the crash.
fn one(
    lab: &Lab,
    model: CrashModel,
    wants: &[Want],
    step: Option<u64>,
    calls: usize,
) -> std::result::Result<u64, String> {
    let world = (lab.world)(model);
    if let (Some(f), Some(_)) = (world.faults(), step) {
        f.crash_at_step(step);
    }
    let mut done = Done::default();
    let ran = lab
        .candidate
        .open(&world, OpenMode::Writer)
        .and_then(|s| script(&*s, wants, calls, &mut done));
    if let (Err(e), None) = (&ran, step) {
        return Err(text("a run with no crash", e));
    }
    let steps = world.faults().map_or(0, |f| f.steps());
    world.crash();
    check(&*lab.candidate, &world, wants, &done)?;
    Ok(steps)
}

fn run(lab: &Lab) -> Outcome {
    match run_all(lab) {
        Ok(()) => Outcome::Pass,
        Err(why) => Outcome::Fail(why),
    }
}

fn run_all(lab: &Lab) -> std::result::Result<(), String> {
    let wants = wants();
    let total = ROUNDS * CALLS;
    for model in [CrashModel::DirtyWindow, CrashModel::AckDurable] {
        let at = |what: String, why: String| format!("{model:?}, crash at {what}: {why}");
        // Between the calls: every backend can do this.
        let mut steps = 0;
        for calls in 0..=total {
            steps = one(lab, model, &wants, None, calls)
                .map_err(|e| at(format!("the end of call {calls}"), e))?;
        }
        if (lab.world)(model).faults().is_none() {
            // Real storage has one model and no steps.
            return Ok(());
        }
        if steps < ROUNDS as u64 {
            return Err(format!("{model:?}: the run had only {steps} steps"));
        }
        for n in 0..steps {
            let got = one(lab, model, &wants, Some(n), total)
                .map_err(|e| at(format!("step {n} of {steps}"), e))?;
            if got != n {
                return Err(at(
                    format!("step {n} of {steps}"),
                    format!("the crash did not come; {got} steps were done"),
                ));
            }
        }
    }
    Ok(())
}
