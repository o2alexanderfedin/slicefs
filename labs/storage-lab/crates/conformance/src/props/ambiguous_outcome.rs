//! After a lost response the caller reads again and finds the whole old or the
//! whole new head; a second try makes no second change.
//!
//! Each call that can lose its answer loses it once.

use super::common::{Check, Say, outcome_or_not_run};
use super::workload::{Target, Work, faults, targets};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Fault, OpenMode};

pub(crate) const PROPERTY: Property = Property {
    name: "ambiguous_outcome",
    rule: "After a lost response the caller reads again and finds the whole old or the whole new head; a second try makes no second change",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

/// One run. Gives how often the fault fired.
fn one(lab: &Lab, model: CrashModel, target: Target, skip: u64) -> Check<u64> {
    let world = lab.new_world(model);
    let f = faults(&world)?;
    let rule = f
        .inject(target.rule(Fault::LostResponse, skip, 1))
        .say("inject")?;
    let mut work = Work::new(1);
    let s = match lab.candidate.open(&world, OpenMode::Writer) {
        Err(e) if e.kind == ErrorKind::Ambiguous => lab.candidate.open(&world, OpenMode::Writer),
        r => r,
    };
    let s = s.say("open as Writer")?;
    while !work.done() {
        match work.step(&*s)? {
            Ok(()) => {}
            Err(e) if e.kind == ErrorKind::Ambiguous => work.look_again(&*s)?,
            Err(e) => {
                work.commit_changed_nothing(&*s, &e)?;
                return Err(format!("step {} gave {e}", work.at));
            }
        }
    }
    work.read(&*s)?.say("the last reads")?;
    let fired = f.fired(rule);
    drop(s);
    world.crash();
    let s = work.after_crash(lab, &world)?;
    work.goes_on(lab, &world, s)?;
    Ok(fired)
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let found = targets(lab, model, Fault::LostResponse)?;
    if found.is_empty() {
        return Ok(Some(
            "no call of the candidate can lose its response".into(),
        ));
    }
    for target in found {
        let mut hits = 0;
        for skip in target.skips(lab.scale == Scale::Full) {
            let Target { space, op, .. } = target;
            hits += one(lab, model, target, skip)
                .map_err(|e| format!("{space:?} {op} number {skip}: {e}"))?;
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
