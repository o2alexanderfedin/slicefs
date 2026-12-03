//! A GC over a list that skips and repeats names never removes a live object
//! and never loses a later put.

use super::common::{
    Check, Say, all_gone, all_there, feed, gc, head, ids, objects, outcome_or_not_run, put,
    restart, writer,
};
use super::workload::{faults, targets_of};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, Exec, Fault, Session};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "sweep_tolerance",
    rule: "A GC over a list that skips and repeats names never removes a live object and never loses a later put",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

const N: usize = 24;
const LEN: usize = 700;
/// The names of one page, so that a GC needs many pages.
const PAGE: usize = 5;
/// The GCs of one run.
const GCS: u64 = 3;

/// Live, dead and put later, in this order.
fn sets(seed: u64) -> [Vec<Vec<u8>>; 3] {
    [1, 2, 3].map(|k| objects(seed * 10 + k, N, LEN))
}

/// A store with the first two sets, and a head.
fn filled(
    lab: &Lab,
    model: CrashModel,
    seed: u64,
) -> Check<(Arc<dyn lab_facade::World>, Arc<dyn Session>)> {
    let world = lab.seeded_world(model, seed);
    let s = writer(lab, &world)?;
    let [live, dead, _] = sets(seed);
    put(&*s, &live)?;
    put(&*s, &dead)?;
    s.commit(None, &head(1)).say("commit")?;
    Ok((world, s))
}

/// One run with a wrong list. Gives how often the fault fired.
fn one(lab: &Lab, model: CrashModel, seed: u64, list: &[Fault]) -> Check<u64> {
    let (world, s) = filled(lab, model, seed)?;
    let [live, dead, later] = sets(seed);
    let f = faults(&world)?;
    f.set_list_page(PAGE).say("set_list_page")?;
    let mut rules = Vec::new();
    for fault in list {
        for t in targets_of(f, *fault) {
            rules.push(f.inject(t.rule(*fault, 0, u32::MAX)).say("inject")?);
        }
    }
    // The lists of the first GC are the ones that the rules wait for.
    for _ in 0..GCS {
        let t = s.gc_begin().say("gc_begin")?;
        feed(&*s, t, &ids(&live)).say("gc_feed")?;
        put(&*s, &later)?;
        // Objects that are dead for this GC are put again while it runs.
        let again = std::thread::scope(|sc| {
            let again = sc.spawn(|| dead[..N / 2].chunks(1).try_for_each(|d| put(&*s, d)));
            let done = s.gc_finish(t, Exec::Auto).say("gc_finish");
            again.join().expect("the put ends").and(done)
        });
        again?;
        all_there(&*s, &live, "live")?;
        all_there(&*s, &later, "put after gc_begin")?;
        all_there(&*s, &dead[..N / 2], "put again during the GC")?;
    }
    let fired = rules.iter().map(|r| f.fired(*r)).sum();
    s.barrier().say("barrier")?;
    f.clear();
    drop(s);
    let s = restart(lab, &world)?;
    all_there(&*s, &live, "live after a crash")?;
    all_there(&*s, &later, "put after gc_begin, after a crash")?;
    all_there(&*s, &dead[..N / 2], "put again, after a crash")?;
    // With a right list the rest goes.
    gc(&*s, &ids(&live))?;
    all_gone(&*s, &dead, "dead")?;
    all_there(&*s, &live, "live at the end")?;
    Ok(fired)
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    // A GC with a right list shows which lists there are.
    let (world, s) = filled(lab, model, 1)?;
    gc(&*s, &ids(&sets(1)[0]))?;
    drop(s);
    for fault in [Fault::ListSkips, Fault::ListRepeats] {
        if targets_of(faults(&world)?, fault).is_empty() {
            return Ok(Some(format!("no list of a GC can have {fault:?}")));
        }
    }
    let seeds = match lab.scale {
        Scale::Small => 4,
        Scale::Full => 100,
    };
    let both = [Fault::ListSkips, Fault::ListRepeats];
    for list in [&both[..1], &both[1..], &both[..]] {
        let mut fired = 0;
        for seed in 1..=seeds {
            fired +=
                one(lab, model, seed, list).map_err(|e| format!("{list:?}, seed {seed}: {e}"))?;
        }
        if fired == 0 {
            return Err(format!("{list:?}: the fault did not fire"));
        }
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
