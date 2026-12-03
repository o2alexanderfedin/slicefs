//! NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right
//! error kind or succeed after a retry, and never wrong bytes; the store works
//! after the fault ends.
//!
//! Each call of the workload gets each fault that it can have, once and for a
//! long time. After a failed sync the store works again after a crash: the
//! session that saw it need not go on, because the bytes are lost for good.

use super::common::{Check, Say, outcome_or_not_run};
use super::workload::{Target, Work, faults, targets};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Fault, Faults, OpenMode, RuleId, Session, World};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "fault_matrix",
    rule: "NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right error kind or succeed after a retry, and never wrong bytes; the store works after the fault ends",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

/// The faults and the error kinds that a candidate may give for each.
/// Ambiguous is right for a change whose end is unknown.
const FAULTS: [(Fault, &[ErrorKind]); 5] = [
    (Fault::NoSpace, &[ErrorKind::NoSpace, ErrorKind::Ambiguous]),
    (
        Fault::Transient,
        &[ErrorKind::Transient, ErrorKind::Ambiguous],
    ),
    (
        Fault::TimedOut,
        &[ErrorKind::TimedOut, ErrorKind::Ambiguous],
    ),
    (Fault::SyncFails, &[ErrorKind::Io, ErrorKind::Ambiguous]),
    (
        Fault::CorruptRead,
        &[ErrorKind::Corrupt, ErrorKind::Ambiguous],
    ),
];

/// A fault that does not end by itself.
const LONG: u32 = 100_000;

/// One fault in one run.
struct Case<'a> {
    lab: &'a Lab,
    model: CrashModel,
    fault: Fault,
    kinds: &'static [ErrorKind],
}

impl Case<'_> {
    fn right_kind(&self, kind: ErrorKind, what: &str) -> Check {
        if !self.kinds.contains(&kind) {
            return Err(format!("{what} gave {kind:?} for {:?}", self.fault));
        }
        Ok(())
    }

    /// Opens, and once more after an error when the fault has ended.
    fn open(&self, world: &Arc<dyn World>, f: &dyn Faults) -> Check<Arc<dyn Session>> {
        match self.lab.candidate.open(world, OpenMode::Writer) {
            Ok(s) => Ok(s),
            Err(e) => {
                self.right_kind(e.kind, "open")?;
                f.clear();
                if self.fault == Fault::SyncFails {
                    world.crash();
                }
                self.lab
                    .candidate
                    .open(world, OpenMode::Writer)
                    .say("open after the fault ended")
            }
        }
    }

    /// Runs the workload. After a failed sync it stops when a step fails two
    /// times.
    fn run(&self, f: &dyn Faults, s: &dyn Session, work: &mut Work) -> Check {
        let mut failed = None;
        while !work.done() {
            let e = match work.step(s)? {
                Ok(()) => continue,
                Err(e) => e,
            };
            let at = work.at;
            if failed == Some(at) {
                // The caller tried again after the fault ended.
                return match self.fault {
                    Fault::SyncFails => Ok(()),
                    _ => Err(format!("step {at} gave {e} after the fault ended")),
                };
            }
            self.right_kind(e.kind, &format!("step {at}"))?;
            failed = Some(at);
            f.clear();
            if e.kind == ErrorKind::Ambiguous {
                // After a failed sync even a good answer says nothing.
                if self.fault == Fault::SyncFails {
                    return Ok(());
                }
                work.look_again(s)?;
            } else {
                work.commit_changed_nothing(s, &e)?;
                work.append_failed();
            }
        }
        f.clear();
        if self.fault != Fault::SyncFails {
            work.read(s)?.say("the last reads")?;
        }
        Ok(())
    }

    /// Gives how often the fault fired.
    fn one(&self, target: Target, skip: u64, times: u32) -> Check<u64> {
        let world = self.lab.new_world(self.model);
        let f = faults(&world)?;
        let rule: RuleId = f
            .inject(target.rule(self.fault, skip, times))
            .say("inject")?;
        let mut work = Work::new(1);
        let s = self.open(&world, f)?;
        self.run(f, &*s, &mut work)?;
        let fired = f.fired(rule);
        drop(s);
        world.crash();
        f.clear();
        let s = work.after_crash(self.lab, &world)?;
        work.goes_on(self.lab, &world, s)?;
        Ok(fired)
    }
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    let mut missing = Vec::new();
    for (fault, kinds) in FAULTS {
        let case = Case {
            lab,
            model,
            fault,
            kinds,
        };
        let found = targets(lab, model, fault)?;
        if found.is_empty() {
            missing.push(fault);
        }
        for target in found {
            let mut hits = 0;
            for skip in target.skips(lab.scale == Scale::Full) {
                for times in [1, LONG] {
                    let Target { space, op, .. } = target;
                    hits += case.one(target, skip, times).map_err(|e| {
                        format!("{fault:?} at {space:?} {op} number {skip}, {times} times: {e}")
                    })?;
                }
            }
            if hits == 0 {
                return Err(format!("{fault:?} at {target:?}: the fault did not fire"));
            }
        }
    }
    if missing.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "no call of the candidate can have {missing:?}"
    )))
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
