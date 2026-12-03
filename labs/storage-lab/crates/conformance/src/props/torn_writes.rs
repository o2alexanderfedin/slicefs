//! A write cut at any byte never shows half an object, half a head or half a
//! log record.
//!
//! Each write of the workload is cut, and the world crashes at the steps
//! after it. Where a cut write gives an error to the candidate (AckDurable),
//! the work goes on.

use super::common::{Check, Say, outcome_or_not_run};
use super::workload::{Target, Work, faults, targets};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, Fault, OpenMode};

pub(crate) const PROPERTY: Property = Property {
    name: "torn_writes",
    rule: "A write cut at any byte never shows half an object, half a head or half a log record",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

/// The steps after the cut that a crash comes at.
const AFTER: u64 = 6;

/// One run. Gives how often the fault fired, and the steps between which it
/// did.
fn one(
    lab: &Lab,
    model: CrashModel,
    seed: u64,
    (target, skip): (Target, u64),
    crash: Option<u64>,
) -> Check<(u64, u64, u64)> {
    let world = lab.seeded_world(model, seed);
    let f = faults(&world)?;
    let rule = f
        .inject(target.rule(Fault::TornWrite, skip, 1))
        .say("inject")?;
    f.crash_at_step(crash);
    let mut work = Work::new(seed);
    let (mut first, mut last) = (0, 0);
    let mut fired = false;
    let mut note = |f: &dyn lab_facade::Faults, before: u64| {
        if !fired && f.fired(rule) > 0 {
            fired = true;
            (first, last) = (before, f.steps());
        }
    };
    let opened = lab.candidate.open(&world, OpenMode::Writer);
    note(f, 0);
    let opened = match opened {
        Err(_) if crash.is_none() => lab.candidate.open(&world, OpenMode::Writer),
        r => r,
    };
    if let Ok(s) = opened {
        let mut again = 0;
        while !work.done() {
            let before = f.steps();
            let got = work.step(&*s)?;
            note(f, before);
            match got {
                Ok(()) => again = 0,
                // After a crash order it can be the crash.
                Err(_) if crash.is_some() => break,
                // The cut gave an error, so the caller tries once more.
                Err(e) if again > 0 => return Err(format!("a second try gave {e}")),
                Err(e) => {
                    again += 1;
                    work.commit_changed_nothing(&*s, &e)?;
                    work.append_failed();
                }
            }
        }
    }
    let fired = f.fired(rule);
    world.crash();
    f.clear();
    let s = work.after_crash(lab, &world)?;
    if fired > 0 {
        work.goes_on(lab, &world, s)?;
    }
    Ok((fired, first, last))
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let found = targets(lab, model, Fault::TornWrite)?;
    if found.is_empty() {
        return Ok(Some("no call of the candidate can be cut".into()));
    }
    let full = lab.scale == Scale::Full;
    for target in found {
        let mut hits = 0;
        for skip in target.skips(full) {
            for seed in 1..=if full { 20 } else { 3 } {
                let at = |e: String| {
                    let Target { space, op, .. } = target;
                    format!("{space:?} {op} number {skip}, seed {seed}: {e}")
                };
                let (fired, first, last) =
                    one(lab, model, seed, (target, skip), None).map_err(at)?;
                if fired == 0 {
                    continue;
                }
                for crash in first..=last + AFTER {
                    let at = |e| at(format!("crash at step {crash}: {e}"));
                    let (fired, ..) =
                        one(lab, model, seed, (target, skip), Some(crash)).map_err(at)?;
                    hits += fired;
                }
            }
        }
        if hits == 0 {
            return Err(format!("{target:?}: the fault did not fire"));
        }
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
