//! Two writers open at the same time. The slow one stops inside its open, at
//! each space call. The fast one opens beside it, writes and syncs. Then the
//! slow one goes on.
//!
//! After that one of them is the newest by its epoch. The newest one can make
//! every call. The other one is fenced. Nothing that the fast one got an Ok
//! for is lost. When the slow open gives an error, the kind must be true: not
//! Corrupt and not NotFound, because the store is good. Then the fast writer
//! goes on, or a new open works.

use super::common::{
    Cases, Check, Failures, Say, all_there, gc, head_number, ids, next_head, objects, put, record,
    replay, writer,
};
use crate::gate::{Beside, OTHER, RaceTrace, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, ErrorKind, Exec, OpenMode, Session, StoreError, World};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "two_openers",
    rule: "When two writers open at the same time, one is the newest and can make every call, the other one is fenced, the epochs differ, and nothing that has an Ok is lost",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 4;
const LEN: usize = 400;
const STOPS: usize = 40;

/// The numbers of the records.
const FIRST: usize = 1;
const FAST: usize = 2;
const LAST: usize = 3;

#[derive(Clone, Copy)]
struct Way {
    two_hosts: bool,
    /// How many writers open and commit one after the other while the slow one
    /// is stopped. The last one is the fast one.
    openers: usize,
    /// The fast one commits. Else its record is only synced.
    commits: bool,
}

/// What every writer can do.
fn can_work(s: &dyn Session, number: usize, what: &str) -> Check {
    let work = || {
        s.log_append(&record(LAST)).say("log_append")?;
        s.fsync().say("fsync")?;
        put(s, &objects(90, N, LEN))?;
        next_head(s, number)?;
        let t = s.gc_begin().say("gc_begin")?;
        let mut keep = Vec::new();
        for set in [1, 2, 90] {
            keep.extend(ids(&objects(set, N, LEN)));
        }
        super::common::feed(s, t, &keep).say("gc_feed")?;
        s.gc_finish(t, Exec::Auto).say("gc_finish")?;
        s.barrier().say("barrier")
    };
    work().map_err(|e| format!("{what}: {e}"))
}

fn fenced(s: &dyn Session, newest: &dyn Session) -> Check {
    let version = newest.head().say("head")?.map(|(_, v)| v);
    let calls = [
        ("log_append", s.log_append(b"never").map(drop)),
        ("put", s.put(&[b"never"], &mut Vec::new())),
        ("gc_begin", s.gc_begin().map(drop)),
        (
            "commit",
            s.commit(version.as_ref(), &super::common::head(99))
                .map(drop),
        ),
    ];
    for (name, got) in calls {
        match got {
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("{name} of the older one gave {e}")),
            Ok(()) => return Err(format!("{name} of the older one worked")),
        }
    }
    Ok(())
}

struct Hosts {
    shared: Arc<dyn World>,
    slow: Arc<dyn World>,
    fast: Arc<dyn World>,
}

fn hosts(lab: &Lab, model: CrashModel, two: bool) -> Check<Hosts> {
    let shared = lab.new_world(model);
    let (slow, fast) = match two {
        true => (lab.new_world(model), lab.new_world(model)),
        false => (shared.clone(), shared.clone()),
    };
    let h = Hosts { shared, slow, fast };
    // A store with a head, a record that no head covers, and a GC that did not
    // end.
    let s = writer(lab, &View::of_host(&h.shared, &h.fast).world())?;
    put(&*s, &objects(1, N, LEN))?;
    // Dead: the GC of the newest writer has something to remove.
    put(&*s, &objects(3, N, LEN))?;
    next_head(&*s, 1)?;
    s.log_append(&record(FIRST)).say("log_append")?;
    s.fsync().say("fsync")?;
    let t = s.gc_begin().say("gc_begin")?;
    s.gc_feed(t, &super::common::sorted(ids(&objects(1, N, LEN))))
        .say("gc_feed")?;
    Ok(h)
}

/// Preserve the typed result of the last commit, together with the session
/// whose put, log append and fsync have already returned Ok.
enum FastRun {
    Complete(Arc<dyn Session>),
    CommitConflict(Arc<dyn Session>, StoreError),
}

/// What the writers do beside the slow open. Gives the fast one.
fn others(lab: &Lab, h: &Hosts, way: Way, trace: &Arc<RaceTrace>) -> Check<FastRun> {
    let world = View::of_host_traced(&h.shared, &h.fast, trace.clone(), "fast").world();
    for i in 1..way.openers {
        let s = writer(lab, &world)?;
        trace.note(
            "fast",
            format!("intermediate open {i} Ok epoch={}", s.epoch().0),
        );
        let version = next_head(&*s, 10 + i)?;
        trace.note(
            "fast",
            format!("intermediate commit {i} Ok version={version:?}"),
        );
    }
    let s = writer(lab, &world)?;
    trace.note("fast", format!("open Ok epoch={}", s.epoch().0));
    put(&*s, &objects(2, N, LEN))?;
    trace.note("fast", "put Ok".into());
    s.log_append(&record(FAST)).say("log_append")?;
    trace.note("fast", "log_append Ok".into());
    s.fsync().say("fsync")?;
    trace.note("fast", "fsync Ok".into());
    if way.commits {
        let expected = s.head().say("head")?.map(|(_, v)| v);
        match s.commit(expected.as_ref(), &super::common::head(20)) {
            Ok(version) => trace.note("fast", format!("commit Ok version={version:?}")),
            Err(e) if e.kind == ErrorKind::CasConflict => {
                trace.note("fast", format!("commit Err {e}"));
                return Ok(FastRun::CommitConflict(s, e));
            }
            Err(e) => return Err(format!("commit: {e}")),
        }
    } else {
        s.barrier().say("barrier")?;
        trace.note("fast", "barrier Ok".into());
    }
    Ok(FastRun::Complete(s))
}

/// A deadline can release the paused opener before the fast script commits.
/// In that schedule a later epoch can legitimately fence the final commit.
/// Prove that outcome, including the acknowledged log and earlier commits,
/// instead of treating any conflict as success or retrying the failed call.
fn after_commit_conflict(
    lab: &Lab,
    h: &Hosts,
    way: Way,
    slow: Arc<dyn Session>,
    fast: Arc<dyn Session>,
) -> Check<Arc<dyn Session>> {
    if way.two_hosts || !way.commits || slow.epoch() <= fast.epoch() {
        return Err("a commit conflict is not proven to be a newer same-host writer".into());
    }
    let old_head = if way.openers == 1 { 1 } else { 9 + way.openers };
    let records = if way.openers == 1 {
        vec![record(FIRST), record(FAST)]
    } else {
        vec![record(FAST)]
    };
    let check = |s: &dyn Session| -> Check {
        if head_number(s)?.0 != old_head {
            return Err("the conflicted commit changed the acknowledged head".into());
        }
        if replay(s)? != records {
            return Err("the acknowledged fsync records were lost or duplicated".into());
        }
        all_there(s, &objects(1, N, LEN), "previously committed objects")
    };
    check(&*slow)?;
    fenced(&*fast, &*slow)?;
    // A rejected older mutation must not change the current head or replay.
    check(&*slow)?;
    drop((slow, fast));
    h.shared.crash();
    let recovered = writer(lab, &View::of_host(&h.shared, &h.fast).world())?;
    check(&*recovered)?;
    // The fast put had no successful barrier or commit, so it was not
    // promised durable. Re-put it after checking the acknowledged state.
    // The subsequent commit, crash and GC must preserve all three sets.
    put(&*recovered, &objects(2, N, LEN))?;
    can_work(&*recovered, 30, "recovered writer after proven fencing")?;
    Ok(recovered)
}

/// Verify every acknowledged final object across reopen and GC.
fn verify_after_work(
    lab: &Lab,
    h: &Hosts,
    way: Way,
    newest: Arc<dyn Session>,
    end_view: impl FnOnce(),
) -> Check {
    let sets = [1, 2, 90].map(|k| objects(k, N, LEN));
    let there = |s: &dyn Session, what: &str| {
        if head_number(s)?.0 != 30 {
            return Err(format!("{what}: the head is not the last one"));
        }
        sets.iter().try_for_each(|set| all_there(s, set, what))
    };
    there(&*newest, "the newest writer")?;
    drop(newest);
    end_view();
    for w in [&h.shared, &h.slow, &h.fast] {
        w.crash();
    }
    for own in [&h.slow, &h.fast] {
        let s = writer(lab, &View::of_host(&h.shared, own).world())?;
        there(&*s, "after a crash")?;
        if !way.two_hosts && !replay(&*s)?.is_empty() {
            return Err("after a crash: a covered or a late record is replayed".into());
        }
        let keep: Vec<_> = sets.iter().flat_map(|set| ids(set)).collect();
        gc(&*s, &keep)?;
        there(&*s, "after a crash and a GC")?;
    }
    Ok(())
}

/// Force the same ordering without relying on physical I/O latency or a
/// wall-clock sleep. This exercises the new oracle even on a fast machine.
fn ordered_conflict_control(lab: &Lab, model: CrashModel) -> Check<bool> {
    let way = Way { two_hosts: false, openers: 3, commits: true };
    let h = hosts(lab, model, false)?;
    let world = View::of_host(&h.shared, &h.fast).world();
    for i in 1..way.openers {
        let s = writer(lab, &world)?;
        next_head(&*s, 10 + i)?;
    }
    let fast = writer(lab, &world)?;
    put(&*fast, &objects(2, N, LEN))?;
    fast.log_append(&record(FAST)).say("log_append")?;
    fast.fsync().say("fsync")?;
    let expected = fast.head().say("head")?.map(|(_, v)| v);
    let slow = writer(lab, &View::of_host(&h.shared, &h.slow).world())?;
    match fast.commit(expected.as_ref(), &super::common::head(20)) {
        Err(e) if e.kind == ErrorKind::CasConflict => {}
        Err(e) => return Err(format!("ordered stale commit returned {e}")),
        Ok(_) => return Err("ordered stale commit succeeded".into()),
    }
    let recovered = after_commit_conflict(lab, &h, way, slow, fast)?;
    verify_after_work(lab, &h, way, recovered, || ())?;
    Ok(true)
}

fn one(lab: &Lab, model: CrashModel, way: Way, at: u64) -> Check<Beside> {
    let h = hosts(lab, model, way.two_hosts)?;
    let trace = Arc::new(RaceTrace::new());
    let view = View::of_host_traced(&h.shared, &h.slow, trace.clone(), "slow");
    let slow_world = view.world();
    let (slow, fast, how) = beside(
        &view,
        at,
        OTHER,
        || {
            let got = lab.candidate.open(&slow_world, OpenMode::Writer);
            trace.note(
                "slow",
                match &got {
                    Ok(s) => format!("open Ok epoch={}", s.epoch().0),
                    Err(e) => format!("open Err {e}"),
                },
            );
            got
        },
        || {
            let got = others(lab, &h, way, &trace);
            if let Err(e) = &got {
                trace.note("fast", format!("Err {e}"));
            }
            got
        },
    );
    if how == Beside::NotStopped {
        return Ok(how);
    }
    let failure = |e: &str| {
        format!(
            "the fast writer: {e}; schedule={how:?}; race trace: {}",
            trace.report()
        )
    };
    let fast = match fast.map_err(|e| failure(&e))? {
        FastRun::Complete(s) => s,
        FastRun::CommitConflict(s, e) => {
            // Only the final commit after successful fsync, and only an
            // observed overlap with a strictly newer same-host epoch.
            if how != Beside::Waited || way.two_hosts {
                return Err(failure(&e.to_string()));
            }
            let slow = slow.map_err(|why| failure(&format!("{e}; slow open: {why}")))?;
            let recovered = after_commit_conflict(lab, &h, way, slow, s)
                .map_err(|why| failure(&format!("{e}; {why}")))?;
            verify_after_work(lab, &h, way, recovered, || view.end())?;
            if std::env::var_os("LAB_CASES").is_some() {
                eprintln!("LAB-TWO-OPENERS verified final-commit fencing and recovery; {e}");
            }
            return Ok(how);
        }
    };
    // The records that a replay must have, when the host is the one of the
    // fast writer.
    let left: Vec<usize> = match (way.commits, way.openers > 1) {
        (true, _) => vec![],
        (false, true) => vec![FAST],
        (false, false) => vec![FIRST, FAST],
    };
    let left: Vec<Vec<u8>> = left.into_iter().map(record).collect();
    let newest = match slow {
        Err(e)
            if !matches!(
                e.kind,
                ErrorKind::CasConflict | ErrorKind::Transient | ErrorKind::Io
            ) =>
        {
            return Err(format!("the slow open gave {e}"));
        }
        Err(_) => match can_work(&*fast, 30, "the fast writer") {
            Ok(()) => fast,
            // The slow one took the epoch before it failed.
            Err(_) => {
                let s = writer(lab, &View::of_host(&h.shared, &h.fast).world())?;
                if replay(&*s)? != left {
                    return Err("a new writer does not replay the right records".into());
                }
                can_work(&*s, 30, "a new writer after the slow open failed")?;
                fenced(&*fast, &*s)?;
                s
            }
        },
        Ok(slow) if slow.epoch() == fast.epoch() => {
            return Err(format!("both have the epoch {}", slow.epoch().0));
        }
        Ok(slow) if slow.epoch() > fast.epoch() => {
            let want = match way.two_hosts {
                true => vec![],
                false => left,
            };
            if replay(&*slow)? != want {
                return Err("the slow writer is the newest, but its replay is wrong".into());
            }
            let number = if way.commits { 20 } else { 9 + way.openers };
            let first = !way.commits && way.openers == 1;
            if head_number(&*slow)?.0 != if first { 1 } else { number } {
                return Err("the slow writer is the newest, but its head is wrong".into());
            }
            can_work(&*slow, 30, "the slow writer is the newest")?;
            fenced(&*fast, &*slow)?;
            slow
        }
        Ok(slow) => {
            fenced(&*slow, &*fast)?;
            if replay(&*fast)? != left {
                return Err("the replay of the fast writer changed".into());
            }
            can_work(&*fast, 30, "the fast writer is the newest")?;
            fenced(&*slow, &*fast)?;
            fast
        }
    };
    verify_after_work(lab, &h, way, newest, || view.end())?;
    Ok(how)
}

fn each_stop(lab: &Lab, model: CrashModel, way: Way) -> Check<bool> {
    let h = hosts(lab, model, way.two_hosts)?;
    let view = View::of_host(&h.shared, &h.slow);
    view.watch(None);
    let s = writer(lab, &view.world())?;
    let calls = view.calls().len();
    drop(s);
    let mut stopped = 0;
    let mut failures = Failures::default();
    for at in stops(calls, STOPS) {
        match one(lab, model, way, at) {
            Ok(how) => stopped += usize::from(how != Beside::NotStopped),
            Err(e) => failures.add(&format!("stopped at call {at} of {calls}"), e),
        }
    }
    failures.done(stopped > 0)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    // The original cases and all their stop points remain mandatory.
    cases.add("ordered stale commit after acknowledged fsync", ordered_conflict_control(lab, model));
    for two_hosts in [false, true] {
        if two_hosts && model != CrashModel::AckDurable {
            continue;
        }
        for (openers, commits) in [(1, true), (1, false), (3, true)] {
            let way = Way {
                two_hosts,
                openers,
                commits,
            };
            let hosts = if two_hosts { "two hosts" } else { "one host" };
            let name = format!("{hosts}, {openers} openers, commit {commits}");
            cases.add(&name, each_stop(lab, model, way));
        }
    }
    cases.outcome()
}
