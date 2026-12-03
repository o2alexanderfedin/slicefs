//! After a lost response the caller reads again and finds the whole old or the
//! whole new head; a second try makes no second change.
//!
//! Each call that can lose its answer loses it once.
//!
//! Then a commit loses its answer and cannot read again at once. The caller
//! reads the head, sees its own one, and runs GCs for it. After a crash each
//! object of the head is there.

use super::common::{
    Check, GRACE, Say, all_there, gc, head, head_number, ids, objects, outcome_or_not_run, put,
    restart, weakness, writer,
};
use super::workload::{Target, Work, faults, targets, targets_of};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Fault, OpenMode};

pub(crate) const PROPERTY: Property = Property {
    name: "ambiguous_outcome",
    rule: "After a lost response the caller reads again and finds the whole old or the whole new head; a second try makes no second change; after GCs for the head that was seen each object of the head survives a crash",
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

/// The commit of head 2 loses an answer. `reads` is 0, or the reads of each
/// kind fail from this one on.
fn seen_head(
    lab: &Lab,
    model: CrashModel,
    (target, skip): (Target, u64),
    reads: u32,
    gcs: usize,
) -> Check {
    let world = lab.new_world(model);
    let f = faults(&world)?;
    let s = writer(lab, &world)?;
    let sets = [1, 2].map(|k| objects(k, 4, 400));
    put(&*s, &sets[0])?;
    let version = s.commit(None, &head(1)).say("commit")?;
    put(&*s, &sets[1])?;
    f.inject(target.rule(Fault::LostResponse, skip, 1))
        .say("inject")?;
    // Only after the answer got lost, so each read of the commit before that
    // stays good.
    let reads_seen = targets_of(f, Fault::Transient);
    let is_read = |t: &&Target| ["get", "get_range", "read_at"].contains(&t.op);
    for t in reads_seen.iter().filter(is_read) {
        if reads > 0 {
            let first = u64::from(reads - 1);
            f.inject(t.rule(Fault::Transient, first, 1000))
                .say("inject")?;
        }
    }
    let done = s.commit(Some(&version), &head(2));
    f.clear();
    match &done {
        Err(e) if e.kind != ErrorKind::Ambiguous && e.kind != ErrorKind::Transient => {
            return Err(format!("the commit gave {e}"));
        }
        _ => {}
    }
    let (number, _) = head_number(&*s)?;
    if number != 2 {
        return Ok(());
    }
    for _ in 0..gcs {
        gc(&*s, &ids(&sets[1]))?;
    }
    if gcs == 0 {
        s.barrier().say("barrier")?;
    }
    drop(s);
    let s = restart(lab, &world)?;
    let (now, _) = head_number(&*s)?;
    if now != number && done.is_ok() {
        return Err(format!("the head is {now}, the commit 2 gave Ok"));
    }
    if now != number {
        weakness(
            PROPERTY.name,
            "a head that head() showed after Ambiguous is gone after a crash",
        );
    }
    match now {
        1 => all_there(&*s, &sets[0], "the head 1 needs it"),
        2 => all_there(&*s, &sets[1], "the head 2 needs it"),
        _ => Err(format!("the head is {now}")),
    }
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let found = targets(lab, model, Fault::LostResponse)?;
    if found.is_empty() {
        return Ok(Some(
            "no call of the candidate can lose its response".into(),
        ));
    }
    for target in found.iter().copied() {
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
    for target in &found {
        for skip in 0..3 {
            for reads in 0..4 {
                for gcs in [0, GRACE] {
                    seen_head(lab, model, (*target, skip), reads, gcs).map_err(|e| {
                        format!(
                            "{:?} {} number {skip} of a commit, reads fail (way {reads}), then {gcs} GCs: {e}",
                            target.space, target.op
                        )
                    })?;
                }
            }
        }
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
