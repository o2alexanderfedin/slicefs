//! After fsync and a crash every record is there. With no fsync the rest is a
//! prefix: no gap, no other order.

use super::common::{Check, Say, Script, outcome, record, replay, restart, writer};
use crate::{Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Result, Session, World};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "fsync_promise",
    rule: "After fsync and a crash every record is there. With no fsync the rest is a prefix: no gap, no other order",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    run,
};

/// The calls of a round: some appends, then one fsync.
const ROUND: usize = 5;
/// The last round has no fsync.
const CALLS: usize = 3 * ROUND + 3;
/// The number of a record after the crash.
const LATER: usize = 1000;

#[derive(Default)]
struct Done {
    /// The records that an append was called for.
    tried: usize,
    /// The records that an fsync with Ok came after.
    synced: usize,
}

fn script(s: &dyn Session, calls: usize, done: &mut Done) -> Result<()> {
    for call in 0..calls {
        if call % ROUND == ROUND - 1 {
            s.fsync()?;
            done.synced = done.tried;
        } else {
            done.tried += 1;
            s.log_append(&record(done.tried - 1))?;
        }
    }
    Ok(())
}

/// Checks the records after the crash and gives them.
fn kept(s: &dyn Session, done: &Done) -> Check<Vec<Vec<u8>>> {
    let records = replay(s)?;
    if records.len() < done.synced {
        return Err(format!(
            "{} records are there, but fsync kept {}",
            records.len(),
            done.synced
        ));
    }
    let tried: Vec<Vec<u8>> = (0..done.tried).map(record).collect();
    if !tried.starts_with(&records) {
        return Err("the records are no prefix of the appended ones".into());
    }
    Ok(records)
}

/// The store goes on after the crash: a new record comes after the old ones.
fn goes_on(lab: &Lab, world: &Arc<dyn World>, done: &Done) -> Check {
    let s = writer(lab, world)?;
    let mut records = kept(&*s, done)?;
    s.log_append(&record(LATER)).say("log_append")?;
    records.push(record(LATER));
    s.fsync().say("fsync")?;
    drop(s);
    let s = restart(lab, world)?;
    if replay(&*s)? != records {
        return Err("a record after the crash, and its fsync, did not work".into());
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let crash = |check: &dyn Fn(&Arc<dyn World>, &Done) -> Check| {
        let script = Script {
            calls: CALLS,
            between: true,
            run: &script,
            check,
        };
        script.crash_everywhere(lab, model)
    };
    outcome(
        crash(&|world, done| kept(&*writer(lab, world)?, done).map(drop))
            .and_then(|()| crash(&|world, done| goes_on(lab, world, done))),
    )
}
