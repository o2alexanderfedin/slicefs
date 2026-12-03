//! A failed sync, with no crash after it. The bytes that it did not save are
//! lost at the next crash, also after a later sync that works, unless they are
//! written again.
//!
//! - `new session`: each sync of a script fails, one at a time. The session is
//!   dropped, and a new writer opens with no crash. All that the new writer
//!   gets an Ok for must survive a crash: its dedup hits with a barrier, its
//!   dedup hits with a commit, and the records that it replays with an fsync.
//! - `two threads`: two calls that sync run at the same time in one session,
//!   and the sync of one of them fails. What has an Ok must survive a crash.
//!
//! - `later session`: the new session reads what it finds and commits with no
//!   put, or a read of its open is wrong, or a get meets an error.
//! - `a GC that is killed`: after a failed sync in a GC. What the system could
//!   save by then is saved.
//! - `old session`: the sync of an older session fails after a new writer
//!   opened and wrote. It ends before the new writer syncs, so a note that it
//!   leaves comes in time.
//! - `beside an open`, `beside a sync`: the same, and the new writer is inside
//!   its open, or inside the call that syncs.
//!
//! An open that gives an error until the crash is a weakness and no Fail.

use super::common::{
    Cases, Check, Say, all_there, feed, head, head_number, ids, next_head, objects, put, record,
    replay, restart, slices, weakness, writer,
};
use super::workload::{Target, faults, targets_of};
use crate::gate::{Beside, SAME, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Exec, Fault, GcTicket, OpenMode, Result, Session, Version, put_all};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "failed_sync",
    rule: "After a failed sync with no crash, also one of an older session, a new session and a thread beside it count no lost byte as saved: what they get an Ok for survives a crash",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

pub(super) const N: usize = 4;
pub(super) const LEN: usize = 400;
/// The most syncs of one kind that fail, one at a time.
const SYNCS: usize = 6;

/// The sets of objects of the script.
pub(super) fn sets() -> [Vec<Vec<u8>>; 3] {
    [1, 2, 3].map(|k| objects(k, N, LEN))
}

/// The records of the script.
const RECORDS: usize = 4;

#[derive(Default)]
pub(super) struct Done {
    /// The commits with Ok.
    heads: usize,
    /// The sets that a barrier or a commit with Ok came after.
    pub(super) sets: usize,
    /// The records that an fsync or a commit with Ok came after.
    records: usize,
    /// The records that the head covers.
    covered: usize,
    /// The records that an append was called for.
    tried: usize,
}

/// Runs until the first error.
pub(super) fn script(s: &dyn Session, done: &mut Done) -> Result<()> {
    let [first, second, third] = sets();
    let put = |set: &[Vec<u8>]| put_all(s, &slices(set), &mut Vec::new());
    let append = |done: &mut Done| {
        done.tried += 1;
        s.log_append(&record(done.tried - 1)).map(drop)
    };
    put(&first)?;
    append(done)?;
    let v = s.commit(None, &head(1))?;
    (done.heads, done.sets) = (1, 1);
    (done.records, done.covered) = (1, 1);
    append(done)?;
    s.fsync()?;
    done.records = 2;
    append(done)?;
    put(&second)?;
    s.barrier()?;
    done.sets = 2;
    append(done)?;
    s.fsync()?;
    done.records = RECORDS;
    put(&third)?;
    let t = s.gc_begin()?;
    let mut live = ids(&first);
    live.extend(ids(&second));
    feed(s, t, &live)?;
    s.gc_finish(t, Exec::Auto)?;
    s.commit(Some(&v), &head(2))?;
    (done.heads, done.sets) = (2, 3);
    done.covered = RECORDS;
    Ok(())
}

/// What the new session gets an Ok for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    PutAndBarrier,
    PutAndCommit,
    Fsync,
    /// Its GC removes what is not live, with no barrier before.
    Gc,
}

const THENS: [Then; 4] = [
    Then::PutAndBarrier,
    Then::PutAndCommit,
    Then::Fsync,
    Then::Gc,
];

/// Gives how often the fault fired.
fn new_session(lab: &Lab, model: CrashModel, target: Target, skip: u64, then: Then) -> Check<u64> {
    let world = lab.new_world(model);
    let f = faults(&world)?;
    let rule = f
        .inject(target.rule(Fault::SyncFails, skip, 1))
        .say("inject")?;
    let mut done = Done::default();
    let Ok(s) = lab.candidate.open(&world, OpenMode::Writer) else {
        return Ok(0);
    };
    let ran = script(&*s, &mut done);
    let fired = f.fired(rule);
    drop(s);
    f.clear();
    if fired == 0 || ran.is_ok() {
        return Ok(fired);
    }
    let s = match lab.candidate.open(&world, OpenMode::Writer) {
        Ok(s) => s,
        Err(e) => {
            weakness(PROPERTY.name, &format!("no open before a crash: {e}"));
            restart(lab, &world)?;
            return Ok(fired);
        }
    };
    let (number, _) = head_number(&*s)?;
    if !(done.heads..=done.heads + 1).contains(&number) {
        return Err(format!(
            "the new session sees the head {number}, {} gave Ok",
            done.heads
        ));
    }
    let all = sets();
    let kept = done.sets.max(number);
    let replayed = replay(&*s)?;
    let mut records: Vec<Vec<u8>> = replayed.clone();
    let mut durable = kept.min(done.sets);
    let mut last = number;
    match then {
        Then::PutAndBarrier => {
            all.iter().try_for_each(|set| put(&*s, set))?;
            s.barrier().say("barrier of the new session")?;
            durable = all.len();
        }
        Then::PutAndCommit => {
            all.iter().try_for_each(|set| put(&*s, set))?;
            s.log_append(&record(50)).say("log_append")?;
            next_head(&*s, 3)?;
            last = 3;
            records.clear();
            durable = all.len();
        }
        Then::Fsync => {
            s.log_append(&record(50)).say("log_append")?;
            s.fsync().say("fsync of the new session")?;
            records.push(record(50));
        }
        Then::Gc => {
            let mut keep = Vec::new();
            for set in &all[..done.sets] {
                keep.extend(ids(set));
            }
            super::common::gc(&*s, &keep)?;
        }
    }
    drop(s);
    let s = restart(lab, &world)?;
    let (got, _) = head_number(&*s)?;
    let heads = match then {
        Then::PutAndCommit => last..=last,
        // A head with no Ok can go.
        _ => done.heads..=number,
    };
    if !heads.contains(&got) {
        return Err(format!("after the crash the head is {got}, not {last}"));
    }
    for (i, set) in all[..durable].iter().enumerate() {
        all_there(&*s, set, &format!("after the crash: lost, set {i}"))?;
    }
    let after = replay(&*s)?;
    if then == Then::Fsync && got == number && after != records {
        return Err(format!(
            "after the crash {} records are replayed, fsync kept {}",
            after.len(),
            records.len()
        ));
    }
    // Of the first session, all that has an Ok.
    let covered = match got {
        0 => 0,
        1 => 1,
        2 => RECORDS.min(done.tried),
        _ => return Ok(fired),
    };
    let before: Vec<Vec<u8>> = (covered..done.records.max(covered)).map(record).collect();
    if !after.starts_with(&before) {
        return Err("after the crash a record is lost that the first fsync kept".into());
    }
    Ok(fired)
}

/// A call that syncs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Call {
    Commit,
    Barrier,
    Fsync,
    Gc,
}

const PAIRS: [(Call, Call); 6] = [
    (Call::Commit, Call::Barrier),
    (Call::Barrier, Call::Commit),
    (Call::Barrier, Call::Barrier),
    (Call::Fsync, Call::Fsync),
    (Call::Commit, Call::Gc),
    (Call::Gc, Call::Commit),
];

struct Two {
    s: Arc<dyn Session>,
    version: Version,
    ticket: GcTicket,
    live: Vec<Vec<u8>>,
    /// One set and one record for each thread.
    own: [Vec<Vec<u8>>; 2],
}

impl Two {
    /// The call of thread `i`. The put and the append come first.
    fn prepare(&self, call: Call, i: usize) -> Check {
        match call {
            Call::Commit | Call::Barrier => put(&*self.s, &self.own[i]),
            Call::Fsync => {
                let r = self.s.log_append(&record(i));
                r.say("log_append").map(drop)
            }
            Call::Gc => Ok(()),
        }
    }

    fn call(&self, call: Call, i: usize) -> Result<()> {
        match call {
            Call::Commit => {
                let expected = Some(&self.version);
                self.s.commit(expected, &head(2 + i)).map(drop)
            }
            Call::Barrier => self.s.barrier(),
            Call::Fsync => self.s.fsync(),
            Call::Gc => self.s.gc_finish(self.ticket, Exec::Auto).map(drop),
        }
    }
}

/// One run. The sync fails that comes `skip` syncs after the start. Gives if
/// the first thread was stopped, and how often the fault fired.
fn two_threads(
    lab: &Lab,
    model: CrashModel,
    (a, b): (Call, Call),
    target: Target,
    skip: u64,
    at: u64,
) -> Check<(Beside, u64, usize)> {
    let world = lab.new_world(model);
    let f = faults(&world)?;
    let view = View::of(&world);
    let s = writer(lab, &view.world())?;
    let [live, dead, ..] = [1, 2, 3].map(|k| objects(k, N, LEN));
    for (l, d) in live.chunks(1).zip(dead.chunks(1)) {
        put(&*s, l)?;
        put(&*s, d)?;
    }
    let version = s.commit(None, &head(1)).say("commit")?;
    let ticket = s.gc_begin().say("gc_begin")?;
    feed(&*s, ticket, &ids(&live)).say("gc_feed")?;
    let two = Two {
        s,
        version,
        ticket,
        live,
        own: [4, 5].map(|k| objects(k, N, LEN)),
    };
    two.prepare(a, 0)?;
    two.prepare(b, 1)?;
    let rule = f
        .inject(target.rule(Fault::SyncFails, skip, 1))
        .say("inject")?;
    let (got_a, got_b, how) = beside(&view, at, SAME, || two.call(a, 0), || two.call(b, 1));
    let calls = view.calls().len();
    let fired = f.fired(rule);
    f.clear();
    // Nothing else may make it good again.
    let Two { s, live, own, .. } = two;
    drop(s);
    view.end();
    let s = restart(lab, &world)?;
    let (number, _) = head_number(&*s)?;
    let mut least = 1;
    for (i, (call, got)) in [(a, &got_a), (b, &got_b)].into_iter().enumerate() {
        if got.is_err() {
            continue;
        }
        match call {
            Call::Commit => {
                least = 2 + i;
                all_there(&*s, &own[i], "lost after the commit of a thread")?;
            }
            Call::Barrier => all_there(&*s, &own[i], "lost after the barrier of a thread")?,
            Call::Fsync => {
                if !replay(&*s)?.contains(&record(i)) {
                    return Err(format!("the record of thread {i} is lost after its fsync"));
                }
            }
            Call::Gc => {}
        }
    }
    if least > 1 && number != least {
        return Err(format!("the head is {number}, the commit {least} gave Ok"));
    }
    all_there(&*s, &live, "live, after a crash")?;
    // A head that is there has all that was put before its commit.
    if number >= 2 {
        all_there(&*s, &own[number - 2], "the head needs it")?;
    }
    Ok((how, fired, calls))
}

fn new_session_cases(lab: &Lab, model: CrashModel, cases: &mut Cases) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    script(&*s, &mut Done::default()).say("a run with no fault")?;
    drop(s);
    for target in targets_of(faults(&world)?, Fault::SyncFails) {
        for then in THENS {
            let name = format!(
                "new session, {:?} {} failed, then {then:?}",
                target.space, target.op
            );
            let mut fired = 0;
            let run = || -> Check<bool> {
                for skip in stops(target.count as usize, SYNCS) {
                    fired += new_session(lab, model, target, skip, then)
                        .map_err(|e| format!("sync number {skip}: {e}"))?;
                }
                Ok(fired > 0)
            };
            cases.add(&name, { run }());
        }
    }
    Ok(())
}

fn two_thread_cases(lab: &Lab, model: CrashModel, cases: &mut Cases) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    script(&*s, &mut Done::default()).say("a run with no fault")?;
    drop(s);
    let targets = targets_of(faults(&world)?, Fault::SyncFails);
    for pair in PAIRS {
        let name = format!("two threads, {:?} beside {:?}", pair.1, pair.0);
        let mut ran = 0;
        let mut run = || -> Check<Option<bool>> {
            // What is acknowledged is durable: a pair that makes no sync is
            // right, and no sync of it can fail.
            if model == CrashModel::AckDurable {
                let mut syncs = 0;
                for target in &targets {
                    syncs += two_threads(lab, model, pair, *target, 0, u64::MAX)?.1;
                }
                if syncs == 0 {
                    return Ok(None);
                }
            }
            for target in &targets {
                // With no stop: the count of the calls.
                let (_, _, calls) = two_threads(lab, model, pair, *target, 1000, u64::MAX)?;
                for at in stops(calls, 12) {
                    for skip in 0..2 {
                        let (how, fired, _) = two_threads(lab, model, pair, *target, skip, at)
                            .map_err(|e| {
                                format!(
                                    "stopped at call {at}, {:?} {} number {skip} failed: {e}",
                                    target.space, target.op
                                )
                            })?;
                        ran += usize::from(how != Beside::NotStopped && fired > 0);
                    }
                }
            }
            Ok(Some(ran > 0))
        };
        cases.add_some(&name, run());
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    if lab.new_world(model).faults().is_none() {
        return Outcome::NotRun("the world has no faults".into());
    }
    let all = new_session_cases(lab, model, &mut cases)
        .and_then(|()| two_thread_cases(lab, model, &mut cases))
        .and_then(|()| super::failed_more::add(lab, model, &mut cases));
    if let Err(e) = all {
        return Outcome::Fail(e);
    }
    cases.outcome()
}
