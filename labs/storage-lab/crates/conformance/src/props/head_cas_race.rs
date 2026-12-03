//! Of 8 threads that commit with the same expected version exactly one wins;
//! the others get CasConflict; the head is the winner's.

use super::common::{Check, head, head_number, outcome, restart, writer};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, ErrorKind, Session, Version};
use std::sync::Barrier;

pub(crate) const PROPERTY: Property = Property {
    name: "head_cas_race",
    rule: "Of 8 threads that commit with the same expected version exactly one wins; the others get CasConflict; the head is the winner's",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const THREADS: usize = 8;
/// The number of a head that must never be published.
const NEVER: usize = 9_000;

/// All threads commit at one time, on one session. Gives the number and the
/// version of the winner.
fn race(s: &dyn Session, expected: Option<&Version>, round: usize) -> Check<(usize, Version)> {
    let start = Barrier::new(THREADS);
    let results = std::thread::scope(|sc| {
        let threads: Vec<_> = (0..THREADS)
            .map(|i| {
                let start = &start;
                sc.spawn(move || {
                    let number = 1 + round * THREADS + i;
                    start.wait();
                    (number, s.commit(expected, &head(number)))
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|t| t.join().expect("the thread ends"))
            .collect::<Vec<_>>()
    });
    let mut winners = Vec::new();
    for (number, r) in results {
        match r {
            Ok(v) => winners.push((number, v)),
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("a loser got {e}")),
        }
    }
    if winners.len() != 1 {
        return Err(format!("{} of {THREADS} threads won", winners.len()));
    }
    Ok(winners.remove(0))
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    let rounds = match lab.scale {
        Scale::Small => 8,
        Scale::Full => 200,
    };
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let mut version: Option<Version> = None;
    let mut number = 0;
    for round in 0..rounds {
        let (winner, v) = race(&*s, version.as_ref(), round)?;
        // The old version, with no race.
        match s.commit(version.as_ref(), &head(NEVER)) {
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("a commit with an old version gave {e}")),
            Ok(_) => return Err("a commit with an old version worked".into()),
        }
        if head_number(&*s)? != (winner, Some(v.clone())) {
            return Err(format!("round {round}: the head is not the winner's"));
        }
        number = winner;
        version = Some(v);
    }
    drop(s);
    let s = restart(lab, &world)?;
    if head_number(&*s)?.0 != number {
        return Err("after a crash the head is not the winner's".into());
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model))
}
