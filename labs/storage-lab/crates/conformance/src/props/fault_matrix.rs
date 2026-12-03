//! NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right
//! error kind or succeed after a retry, and never wrong bytes; the store works
//! after the fault ends. The same for a server that answers 409, 412 or 404
//! to a call with a condition.
//!
//! Each call of the workload gets each fault that it can have, once and for a
//! long time. The fault ends at the first error that the caller sees. After
//! that no call may fail.
//!
//! The kinds are strict:
//!
//! - Ambiguous is only for a changing call whose sync failed or did not come
//!   to an end. A read error is never Ambiguous, and no fault that changes
//!   nothing is.
//! - CasConflict is never right for 409: the server did not compare. For 412
//!   and 404 it is right only where the caller gave a version, so in a commit
//!   and in an open.
//! - `Bad` of `verify` is wrong when only one read was wrong.
//!
//! After a failed sync the session can stop: each later call works or gives
//! Io, and a read never loses an object. `failed_sync` looks at the sessions
//! after it. A retry has an end.

use super::common::{Check, Say, ids, next_head, objects, outcome_or_not_run, put, writer};
use super::workload::{Do, SCRIPT, Target, Work, faults, targets};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{
    CrashModel, ErrorKind, Exec, Fault, Faults, OpenMode, RuleId, Session, Verdict, World,
};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "fault_matrix",
    rule: "NoSpace, Transient, TimedOut, SyncFails and CorruptRead each give the right error kind or succeed after a retry, and never wrong bytes; the store works after the fault ends",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

pub(crate) const CONDITIONS: Property = Property {
    name: "conditional_faults",
    rule: "A server that answers 409, 412 or 404 to a call with a condition, and changes nothing, gives a retry with an end, or Transient; CasConflict only for 412 and 404 of a commit or an open; the store works after the fault ends",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run: run_conditions,
};

const FAULTS: [Fault; 5] = [
    Fault::NoSpace,
    Fault::Transient,
    Fault::TimedOut,
    Fault::SyncFails,
    Fault::CorruptRead,
];

const ANSWERS: [Fault; 3] = [
    Fault::Conflict409,
    Fault::Precondition412,
    Fault::Missing404,
];

/// The right error kind of a call for a fault.
fn right(fault: Fault, target: Target, step: Option<Do>, kind: ErrorKind) -> bool {
    let sync = matches!(target.op, "sync" | "sync_dir" | "flush");
    let changing = matches!(step, Some(Do::Put(_) | Do::Append | Do::Commit(_) | Do::Gc));
    if kind == ErrorKind::Ambiguous {
        return sync && changing;
    }
    // `None` is the open.
    let compares = matches!(step, None | Some(Do::Commit(_)));
    match fault {
        Fault::NoSpace => kind == ErrorKind::NoSpace,
        Fault::Transient => kind == ErrorKind::Transient,
        Fault::TimedOut => kind == ErrorKind::TimedOut,
        Fault::SyncFails => kind == ErrorKind::Io,
        Fault::CorruptRead => kind == ErrorKind::Corrupt,
        Fault::Conflict409 => kind == ErrorKind::Transient,
        Fault::Precondition412 | Fault::Missing404 => {
            kind == ErrorKind::Transient || (kind == ErrorKind::CasConflict && compares)
        }
        _ => false,
    }
}

/// A fault that fires more often than this in one run is tried with no end.
const END: u64 = 3000;

/// A fault that does not end by itself.
const LONG: u32 = 100_000;

/// One fault in one run.
struct Case<'a> {
    lab: &'a Lab,
    model: CrashModel,
    fault: Fault,
}

impl Case<'_> {
    fn right_kind(&self, target: Target, step: Option<Do>, kind: ErrorKind, what: &str) -> Check {
        if !right(self.fault, target, step, kind) {
            return Err(format!("{what} gave {kind:?} for {:?}", self.fault));
        }
        Ok(())
    }

    /// Opens, and once more after an error when the fault has ended.
    fn open(
        &self,
        target: Target,
        world: &Arc<dyn World>,
        f: &dyn Faults,
    ) -> Check<Arc<dyn Session>> {
        match self.lab.candidate.open(world, OpenMode::Writer) {
            Ok(s) => Ok(s),
            Err(e) => {
                self.right_kind(target, None, e.kind, "open")?;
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

    /// Runs the workload. After a failed sync it stops at the second error.
    fn run(&self, target: Target, f: &dyn Faults, s: &dyn Session, work: &mut Work) -> Check {
        let mut failed = false;
        while !work.done() {
            let e = match work.step(s)? {
                Ok(()) => continue,
                Err(e) => e,
            };
            let at = work.at;
            let what = format!("step {at}");
            if failed && self.fault == Fault::SyncFails {
                // The session stopped. That must be clear, and reads still
                // lose nothing.
                self.right_kind(target, Some(SCRIPT[at]), e.kind, &what)?;
                return work.reads_lose_nothing(s);
            }
            if failed {
                return Err(format!("{what} gave {e} after the fault ended"));
            }
            self.right_kind(target, Some(SCRIPT[at]), e.kind, &what)?;
            failed = true;
            f.clear();
            if e.kind == ErrorKind::Ambiguous {
                // After a failed sync even a good answer says nothing.
                if self.fault == Fault::SyncFails {
                    return work.reads_lose_nothing(s);
                }
                work.look_again(s)?;
            } else {
                work.commit_changed_nothing(s, &e)?;
                work.append_failed();
            }
        }
        f.clear();
        if self.fault == Fault::SyncFails {
            return work.reads_lose_nothing(s);
        }
        work.read(s)?.say("the last reads")
    }

    /// Gives how often the fault fired.
    fn one(&self, target: Target, skip: u64, times: u32) -> Check<u64> {
        let world = self.lab.new_world(self.model);
        let f = faults(&world)?;
        let rule: RuleId = f
            .inject(target.rule(self.fault, skip, times))
            .say("inject")?;
        let mut work = Work::new(1);
        work.one_wrong_read = self.fault == Fault::CorruptRead && times == 1;
        let s = self.open(target, &world, f)?;
        self.run(target, f, &*s, &mut work)?;
        let fired = f.fired(rule);
        if fired > END {
            return Err(format!("the call was tried {fired} times, with no end"));
        }
        drop(s);
        world.crash();
        f.clear();
        let s = work.after_crash(self.lab, &world)?;
        work.goes_on(self.lab, &world, s)?;
        Ok(fired)
    }
}

/// `all`: each call that can have the fault must get it. Else a call with no
/// condition is fine.
fn check(lab: &Lab, model: CrashModel, faults: &[Fault], all: bool) -> Check<Option<String>> {
    let mut missing = Vec::new();
    for fault in faults.iter().copied() {
        let case = Case { lab, model, fault };
        let mut any = 0;
        for target in targets(lab, model, fault)? {
            let mut hits = 0;
            for skip in target.skips(lab.scale == Scale::Full) {
                for times in [1, LONG] {
                    let Target { space, op, .. } = target;
                    hits += case.one(target, skip, times).map_err(|e| {
                        format!("{fault:?} at {space:?} {op} number {skip}, {times} times: {e}")
                    })?;
                }
            }
            if hits == 0 && all {
                return Err(format!("{fault:?} at {target:?}: the fault did not fire"));
            }
            any += hits;
        }
        if any == 0 {
            missing.push(fault);
        }
    }
    if missing.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "no call of the candidate can have {missing:?}"
    )))
}

/// One read of a verify is wrong, the next one is right: the object is good.
fn verify_reads_again(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let set = objects(31, 4, 300);
    put(&*s, &set)?;
    next_head(&*s, 1)?;
    let f = faults(&world)?;
    for target in targets(lab, model, Fault::CorruptRead)? {
        for skip in 0..4 {
            for id in ids(&set) {
                f.clear();
                f.inject(target.rule(Fault::CorruptRead, skip, 1))
                    .say("inject")?;
                let mut out = Vec::new();
                match s.verify(&[id], Exec::Host, &mut out) {
                    Ok(()) if out == [Verdict::Good] => {}
                    Err(e) if e.kind == ErrorKind::Corrupt => {}
                    got => {
                        return Err(format!(
                            "CorruptRead at {:?} {} number {skip}: verify says {out:?} for a good object after one wrong read ({got:?})",
                            target.space, target.op
                        ));
                    }
                }
            }
        }
    }
    f.clear();
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let verify = verify_reads_again(lab, model);
    match (check(lab, model, &FAULTS, true), verify) {
        (Err(a), Err(b)) => Outcome::Fail(format!("{a}; {b}")),
        (_, Err(e)) => Outcome::Fail(e),
        (r, Ok(())) => outcome_or_not_run(r),
    }
}

fn run_conditions(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model, &ANSWERS, false))
}
