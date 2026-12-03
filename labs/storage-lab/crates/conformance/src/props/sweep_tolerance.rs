//! A GC over a list that skips and repeats names never removes a live object
//! and never loses a later put.
//!
//! The list is also wrong at an open. After that it is right again. Then a
//! put of what the open did not see, a GC and a crash lose nothing that was
//! committed. And after `gc_begin` a caller that walks its tree finds each
//! committed object: it cannot make a live set without that.

use super::common::{
    Cases, Check, Say, all_go, all_there, feed, gc, head, ids, next_head, objects, put, restart,
    writer,
};
use super::workload::{faults, targets_of};
use crate::{BOTH, Backend, Lab, Outcome, Property, Scale};
use lab_facade::{CrashModel, Exec, Fault, Session};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "sweep_tolerance",
    rule: "A list that skips and repeats names, in a GC or at an open, never makes a GC remove a live object, never loses a later put, and hides no committed object after the next gc_begin",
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
    all_go(&*s, &ids(&live), &dead, "dead")?;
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

/// What the caller does after an open with a wrong list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    /// A GC.
    Gc,
    /// It puts the live objects again, then a GC.
    PutThenGc,
    /// The same after `gc_begin`.
    BeginThenPut,
    /// The same, and a commit.
    PutThenCommit,
    /// `gc_begin`, and then it reads all live objects.
    Walk,
}

const THENS: [Then; 5] = [
    Then::Gc,
    Then::PutThenGc,
    Then::BeginThenPut,
    Then::PutThenCommit,
    Then::Walk,
];

/// An open with a wrong list. Gives how often the fault fired.
fn at_open(lab: &Lab, model: CrashModel, seed: u64, fault: Fault, then: Then) -> Check<u64> {
    let (world, s) = filled(lab, model, seed)?;
    let [live, dead, _] = sets(seed);
    // A GC that did not end leaves what an open cleans up.
    let t = s.gc_begin().say("gc_begin")?;
    feed(&*s, t, &ids(&live)).say("gc_feed")?;
    s.barrier().say("barrier")?;
    drop(s);
    let f = faults(&world)?;
    f.set_list_page(PAGE).say("set_list_page")?;
    let mut rules = Vec::new();
    for t in targets_of(f, fault) {
        rules.push(f.inject(t.rule(fault, 0, u32::MAX)).say("inject")?);
    }
    let s = writer(lab, &world)?;
    let fired = rules.iter().map(|r| f.fired(*r)).sum();
    f.clear();
    match then {
        Then::Gc => gc(&*s, &ids(&live))?,
        Then::PutThenGc => {
            put(&*s, &live)?;
            gc(&*s, &ids(&live))?;
        }
        Then::BeginThenPut | Then::PutThenCommit => {
            let t = s.gc_begin().say("gc_begin")?;
            put(&*s, &live)?;
            feed(&*s, t, &ids(&live)).say("gc_feed")?;
            s.gc_finish(t, Exec::Auto).say("gc_finish")?;
            if then == Then::PutThenCommit {
                next_head(&*s, 2)?;
            }
        }
        Then::Walk => {
            s.gc_begin().say("gc_begin")?;
            let got = super::common::get(&*s, &ids(&live), Exec::Auto)?;
            if let Some(i) = got.iter().position(Option::is_none) {
                return Err(format!(
                    "after gc_begin with a right list: committed object {i} does not exist"
                ));
            }
        }
    }
    drop(s);
    let s = restart(lab, &world)?;
    all_there(&*s, &live, "committed, after a crash: live")?;
    gc(&*s, &ids(&live))?;
    all_there(&*s, &live, "committed, after the next GC: live")?;
    all_go(&*s, &ids(&live), &dead, "dead")?;
    Ok(fired)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    match check(lab, model) {
        Ok(Some(why)) => return Outcome::NotRun(why),
        Ok(None) => cases.add("list of a GC", Ok(true)),
        Err(e) => cases.add("list of a GC", Err(e)),
    }
    let seeds = match lab.scale {
        Scale::Small => 4,
        Scale::Full => 100,
    };
    for fault in [Fault::ListSkips, Fault::ListRepeats] {
        for then in THENS {
            // A design with no list at an open has nothing to show here.
            let r = (1..=seeds).try_for_each(|seed| {
                at_open(lab, model, seed, fault, then)
                    .map(drop)
                    .map_err(|e| format!("seed {seed}: {e}"))
            });
            let name = format!("{fault:?} at an open, then {then:?}");
            cases.add(&name, r.map(|()| true));
        }
    }
    cases.outcome()
}
