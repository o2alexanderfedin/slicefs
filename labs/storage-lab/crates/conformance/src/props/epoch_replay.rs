//! After a crash between the head change and the log drop nothing is replayed
//! twice and nothing is lost.
//!
//! The number of a head is the count of the records that it covers. So the
//! head and the replay together must give each record once. A Reader looks
//! first, because the open of a Writer may clean the log.

use super::common::{
    Check, Say, Script, head, head_number, outcome, record, replay, restart, writer, wrong,
};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, ErrorKind, OpenMode, Result, Session, Version, World};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "epoch_replay",
    rule: "After a crash between the head change and the log drop nothing is replayed twice and nothing is lost",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// A call of the script.
#[derive(Clone, Copy)]
enum Call {
    Append,
    Fsync,
    Commit,
    /// A commit with an old version. It must change nothing.
    Stale,
}

use Call::{Append as A, Commit as C, Fsync as F, Stale as X};

/// Commits come with and with no fsync before them.
const SCRIPT: [Call; 17] = [A, A, F, A, C, A, F, A, X, C, A, A, C, A, F, A, X];
/// The number of a head that must never be published.
const NEVER: usize = 9_000;
/// The numbers of the records and of the head after the crash.
const LATER: [usize; 3] = [1000, 1001, 1002];
const LATER_HEAD: usize = 2000;

#[derive(Default)]
struct Done {
    /// The records that an append was called for.
    tried: usize,
    /// The records that must be there: an fsync or a commit came after them.
    kept: usize,
    /// The number of the last commit with Ok, and of the last one called.
    committed: usize,
    commit_tried: usize,
}

fn script(s: &dyn Session, calls: usize, done: &mut Done) -> Result<()> {
    let mut version: Option<Version> = None;
    for call in &SCRIPT[..calls] {
        match call {
            A => {
                done.tried += 1;
                s.log_append(&record(done.tried - 1))?;
            }
            F => {
                s.fsync()?;
                done.kept = done.tried;
            }
            C => {
                done.commit_tried = done.tried;
                version = Some(s.commit(version.as_ref(), &head(done.tried))?);
                done.committed = done.tried;
                done.kept = done.tried;
            }
            X => match s.commit(None, &head(NEVER)) {
                Err(e) if e.kind == ErrorKind::CasConflict => {}
                Err(e) => return Err(e),
                Ok(_) => return wrong("commit", "an old version worked"),
            },
        }
    }
    Ok(())
}

/// Checks the head and the replay. Gives the count of the covered records and
/// the count of all records.
fn look(s: &dyn Session, done: &Done) -> Check<(usize, usize)> {
    let (covered, _) = head_number(s)?;
    if covered != done.committed && covered != done.commit_tried {
        return Err(format!(
            "the head covers {covered} records; the commits were {} (Ok) and {} (called)",
            done.committed, done.commit_tried
        ));
    }
    let got = replay(s)?;
    if (0..covered).any(|i| got.contains(&record(i))) {
        return Err(format!(
            "a record that the head {covered} covers is replayed"
        ));
    }
    let rest: Vec<Vec<u8>> = (covered..done.tried).map(record).collect();
    if !rest.starts_with(&got) {
        return Err(format!(
            "the replay after the head {covered} has a gap or another order"
        ));
    }
    let all = covered + got.len();
    if all < done.kept {
        return Err(format!(
            "{all} records are there, but {} must be there",
            done.kept
        ));
    }
    Ok((covered, all))
}

/// The head and the replay must be exactly these.
fn exact(s: &dyn Session, covered: usize, records: &[usize], what: &str) -> Check {
    let want: Vec<Vec<u8>> = records.iter().map(|i| record(*i)).collect();
    if head_number(s)?.0 != covered || replay(s)? != want {
        return Err(format!("{what}: the head or the replay is wrong"));
    }
    Ok(())
}

fn check(lab: &Lab, world: &Arc<dyn World>, done: &Done) -> Check {
    // Before the first durable change there can be no store to read.
    if done.kept > 0 {
        let s = lab.candidate.open(world, OpenMode::Reader);
        look(&*s.say("open as Reader")?, done)?;
    }
    let s = writer(lab, world)?;
    let (covered, all) = look(&*s, done)?;
    // The store goes on, with an fsync, then with a commit.
    s.log_append(&record(LATER[0])).say("log_append")?;
    s.log_append(&record(LATER[1])).say("log_append")?;
    s.fsync().say("fsync")?;
    drop(s);
    let s = restart(lab, world)?;
    let records: Vec<usize> = (covered..all).chain([LATER[0], LATER[1]]).collect();
    exact(&*s, covered, &records, "after new records")?;
    let (_, version) = head_number(&*s)?;
    s.commit(version.as_ref(), &head(LATER_HEAD))
        .say("commit")?;
    drop(s);
    let s = restart(lab, world)?;
    exact(&*s, LATER_HEAD, &[], "after a new commit")?;
    s.log_append(&record(LATER[2])).say("log_append")?;
    s.fsync().say("fsync")?;
    drop(s);
    let s = restart(lab, world)?;
    exact(&*s, LATER_HEAD, &LATER[2..], "after the last record")
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let script = Script {
        calls: SCRIPT.len(),
        between: true,
        run: &script,
        check: &|world, done| check(lab, world, done),
    };
    outcome(script.crash_everywhere(lab, model))
}
