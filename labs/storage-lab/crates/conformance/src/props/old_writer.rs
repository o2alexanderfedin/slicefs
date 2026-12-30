//! A call of an older writer that is on its way when a newer writer opens
//! changes nothing that the newer one needs.
//!
//! The old writer stops inside a call, at each of its space calls. So it has
//! passed its check. Then a new writer opens, hits objects that are dead for
//! the old one, writes and commits. A third writer opens and commits, so that
//! a number that the old one picked is old or free again. Then the old call
//! goes on.
//!
//! After that: the head is the one of the newest writer; the old call gave
//! CasConflict, or it was done before the new writer opened; no object of the
//! newer writers is lost, also after their GC, after a crash and after a dedup
//! hit; the newest writer can still work; a log record of the old one is in
//! the replay of the new one, or it gave CasConflict and never comes.
//!
//! Both writers are on one host, and then on two hosts that share the blobs
//! and the refs. Two hosts need an S3 store, so they have only AckDurable.

use super::common::{
    Cases, Check, Failures, Say, all_there, feed, gc, head, head_number, ids, next_head, objects,
    put, record, replay, slices, writer,
};
use crate::gate::{Beside, OTHER, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, ErrorKind, Exec, Fault, FaultRule, GcTicket, Result, SeededSource, Session, World,
};
use std::sync::Arc;
use std::time::Instant;

pub(crate) const PROPERTY: Property = Property {
    name: "old_writer",
    rule: "A call of an older writer that is stopped at any space call while newer writers open, hit, write, collect and commit publishes no head, loses no object of a newer writer and leaves no log record that the newer writer does not replay",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 4;
const LEN: usize = 400;
/// The most stops of one case.
const STOPS: usize = 30;

/// The call that stops.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Call {
    GcFinish,
    WholeGc,
    Commit,
    /// The answer of the commit gets lost, and then it stops.
    CommitLost,
    Barrier,
    Put,
    Stream,
    Append,
}

const CALLS: [Call; 8] = [
    Call::GcFinish,
    Call::WholeGc,
    Call::Commit,
    Call::CommitLost,
    Call::Barrier,
    Call::Put,
    Call::Stream,
    Call::Append,
];

/// What differs between the runs of one call.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Way {
    /// The new writers are on another host.
    two_hosts: bool,
    /// They commit. Else they only open and look.
    commits: bool,
    /// The GC of the newest one.
    gc: NewGc,
}

/// The GC of the newest writer, after the old call.
#[derive(Clone, Copy, PartialEq, Debug)]
enum NewGc {
    /// The objects that the old writer staged are dead.
    StagedDead,
    /// They are in the live set.
    StagedLive,
    /// There is no GC.
    None,
}

/// The sets of objects.
struct Sets {
    live: Vec<Vec<u8>>,
    /// Dead for the old writer, hit by the new one.
    hit: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
    /// Put by the old writer, with no barrier: before the call, or in it.
    staged: Vec<Vec<u8>>,
    /// Put by the new one.
    new: Vec<Vec<u8>>,
}

impl Sets {
    fn new() -> Self {
        let [live, hit, dead, staged, new] = [1, 2, 3, 4, 5].map(|k| objects(k, N, LEN));
        Sets {
            live,
            hit,
            dead,
            staged,
            new,
        }
    }
}

/// The numbers of the records.
const FIRST: usize = 1;
const LATE: usize = 2;
const NEW: usize = 3;

/// The head that the old call publishes, when it does.
const OLD_HEAD: usize = 2;

struct Run<'a> {
    lab: &'a Lab,
    way: Way,
    call: Call,
    sets: Sets,
    shared: Arc<dyn World>,
    /// The own space of the host of the new writers.
    host2: Arc<dyn World>,
    old_view: Arc<View>,
    old: Arc<dyn Session>,
}

impl<'a> Run<'a> {
    fn new(lab: &'a Lab, model: CrashModel, call: Call, way: Way) -> Check<Self> {
        let shared = lab.new_world(model);
        let (host1, host2) = match way.two_hosts {
            true => (lab.new_world(model), lab.new_world(model)),
            false => (shared.clone(), shared.clone()),
        };
        let sets = Sets::new();
        let old_view = View::of_host(&shared, &host1);
        let old = writer(lab, &old_view.world())?;
        for set in [&sets.live, &sets.hit, &sets.dead] {
            put(&*old, set)?;
        }
        old.commit(None, &head(1)).say("commit")?;
        old.log_append(&record(FIRST)).say("log_append")?;
        old.fsync().say("fsync")?;
        // A put of objects that nobody syncs.
        if !matches!(call, Call::GcFinish | Call::WholeGc | Call::Put) {
            put(&*old, &sets.staged)?;
        }
        Ok(Run {
            lab,
            way,
            call,
            sets,
            shared,
            host2,
            old_view,
            old,
        })
    }

    /// The call of the old writer.
    fn old_call(&self, ticket: Option<GcTicket>) -> Result<()> {
        let s = &*self.old;
        match (self.call, ticket) {
            (Call::GcFinish, Some(t)) => s.gc_finish(t, Exec::Auto).map(drop),
            (Call::GcFinish | Call::WholeGc, _) => {
                let t = s.gc_begin()?;
                feed(s, t, &ids(&self.sets.live))?;
                s.gc_finish(t, Exec::Auto).map(drop)
            }
            (Call::Commit | Call::CommitLost, _) => {
                let version = s.head()?.map(|(_, v)| v);
                s.commit(version.as_ref(), &head(OLD_HEAD)).map(drop)
            }
            (Call::Barrier, _) => s.barrier(),
            (Call::Put, _) => {
                let mut all = slices(&self.sets.staged);
                all.push(&self.sets.hit[0]);
                all.push(b"new of the old writer");
                s.put(&all, &mut Vec::new())
            }
            (Call::Stream, _) => s.write_stream(&mut SeededSource::new(3, 70_000)).map(drop),
            (Call::Append, _) => {
                s.log_append(&record(LATE))?;
                // It is no changing call, so its answer does not count here.
                let _ = s.fsync();
                Ok(())
            }
        }
    }

    /// The GC that the call ends.
    fn ticket(&self) -> Check<Option<GcTicket>> {
        if self.call != Call::GcFinish {
            return Ok(None);
        }
        let t = self.old.gc_begin().say("gc_begin")?;
        feed(&*self.old, t, &ids(&self.sets.live)).say("gc_feed")?;
        Ok(Some(t))
    }

    fn new_writer(&self) -> Check<Arc<dyn Session>> {
        let world = View::of_host(&self.shared, &self.host2).world();
        writer(self.lab, &world)
    }

    /// The objects that the newer writers need.
    fn needed(&self) -> Vec<Vec<u8>> {
        let mut out = self.sets.live.clone();
        if self.way.commits {
            out.extend(self.sets.hit.clone());
            out.extend(self.sets.new.clone());
        }
        out
    }
}

/// What the new writer saw.
struct Saw {
    head: usize,
    records: Vec<Vec<u8>>,
    third: Arc<dyn Session>,
}

/// What the new writers do while the old call is stopped.
fn newer(r: &Run) -> Check<Saw> {
    let s = r.new_writer()?;
    let (number, _) = head_number(&*s)?;
    let records = replay(&*s)?;
    all_there(&*s, &r.sets.live, "live, at the open of a new writer")?;
    if !r.way.commits {
        return Ok(Saw {
            head: number,
            records,
            third: s,
        });
    }
    put(&*s, &r.sets.hit)?;
    put(&*s, &r.sets.new)?;
    s.log_append(&record(NEW))
        .say("log_append of the new writer")?;
    next_head(&*s, 10)?;
    drop(s);
    let third = r.new_writer()?;
    if !replay(&*third)?.is_empty() {
        return Err("a covered record is replayed".into());
    }
    next_head(&*third, 11)?;
    Ok(Saw {
        head: number,
        records,
        third,
    })
}

/// The answer of the old call must fit to what the new writer saw.
fn answer(r: &Run, saw: &Saw, got: &Result<()>, lost: bool) -> Check {
    let name = format!("{:?} of the old writer", r.call);
    let published = saw.head == OLD_HEAD;
    match (r.call, got) {
        (Call::Commit | Call::CommitLost, Ok(())) if !published => {
            return Err(format!("{name} gave Ok, but its head was never published"));
        }
        (Call::Commit | Call::CommitLost, Err(e))
            if published && e.kind == ErrorKind::CasConflict =>
        {
            return Err(format!(
                "{name} gave CasConflict, but its head was published"
            ));
        }
        // A log record of one host can come before the new writer of another
        // host: that one does not see it.
        (Call::Append, Ok(())) if !r.way.two_hosts => {
            if !saw.records.contains(&record(LATE)) {
                return Err(format!(
                    "{name} gave Ok, but the new writer does not replay the record"
                ));
            }
        }
        (Call::Append, Err(_)) if saw.records.contains(&record(LATE)) => {
            return Err(format!(
                "{name} gave an error, but the new writer replays the record"
            ));
        }
        _ => {}
    }
    match got {
        Ok(()) => Ok(()),
        Err(e) if e.kind == ErrorKind::CasConflict => Ok(()),
        Err(e) if lost && e.kind == ErrorKind::Ambiguous => Ok(()),
        // It is no changing call.
        Err(_) if r.call == Call::Barrier => Ok(()),
        Err(e) => Err(format!("{name} gave {e}, not CasConflict")),
    }
}

/// The old writer can do nothing more.
fn fenced(r: &Run, third: &dyn Session) -> Check {
    let version = third.head().say("head")?.map(|(_, v)| v);
    let s = &*r.old;
    let conflict = |what: &str, got: Result<()>| match got {
        Err(e) if e.kind == ErrorKind::CasConflict => Ok(()),
        Err(e) => Err(format!("then {what} of the old writer gave {e}")),
        Ok(()) => Err(format!("then {what} of the old writer worked")),
    };
    conflict("put", s.put(&[b"never"], &mut Vec::new()))?;
    conflict("log_append", s.log_append(b"never").map(drop))?;
    conflict("gc_begin", s.gc_begin().map(drop))?;
    let never = s.commit(version.as_ref(), &head(99)).map(drop);
    conflict("commit", never)
}

/// The head, the objects and the records, seen by a newer session.
fn look(r: &Run, s: &dyn Session, number: usize, records: &[usize], what: &str) -> Check {
    let (got, _) = head_number(s)?;
    if got != number {
        return Err(format!("{what}: the head is {got}, not {number}"));
    }
    all_there(s, &r.needed(), &format!("{what}: object of a newer writer"))?;
    let want: Vec<Vec<u8>> = records.iter().map(|n| record(*n)).collect();
    let got = replay(s)?;
    if got != want {
        return Err(format!(
            "{what}: the replay has {} records, not the right {}",
            got.len(),
            want.len()
        ));
    }
    Ok(())
}

/// Diagnostics only. Record completed stages and existing storage counters,
/// without adding storage operations or changing any scheduling deadline.
fn progress(start: Instant, stage: &str, world: &dyn World) {
    if std::env::var_os("LAB_CASES").is_some() {
        let counters = world.meter().snapshot();
        eprintln!(
            "LAB-OLD-WRITER stage={stage} elapsed_ms={} syncs={} fs_syncs={}",
            start.elapsed().as_millis(),
            counters.get("syncs").copied().unwrap_or(0),
            counters.get("fs_syncs").copied().unwrap_or(0),
        );
    }
}

/// One run. Gives how the new writers ran beside the old call. A wrong answer
/// of the old writer does not stop the run: the loss is worse.
fn one(lab: &Lab, model: CrashModel, call: Call, way: Way, at: u64) -> Check<Beside> {
    let mut answers = Vec::new();
    let r = run_one(lab, model, call, way, at, &mut answers);
    let texts: Vec<String> = match r {
        Ok(how) if answers.is_empty() => return Ok(how),
        Ok(_) => answers,
        Err(e) => answers.into_iter().chain([e]).collect(),
    };
    Err(texts.join(" // "))
}

fn run_one(
    lab: &Lab,
    model: CrashModel,
    call: Call,
    way: Way,
    at: u64,
    answers: &mut Vec<String>,
) -> Check<Beside> {
    let start = Instant::now();
    let r = Run::new(lab, model, call, way)?;
    let ticket = r.ticket()?;
    progress(start, "setup", &*r.shared);
    let lost = match call {
        Call::CommitLost => lose_answer(&r)?,
        _ => false,
    };
    let (got, saw, how) = beside(
        &r.old_view,
        at,
        OTHER,
        || r.old_call(ticket),
        || {
            if let (Call::CommitLost, Some(f)) = (call, r.shared.faults()) {
                // Only an answer of the old call gets lost.
                f.clear();
            }
            newer(&r)
        },
    );
    progress(start, "race-joined", &*r.shared);
    if how == Beside::NotStopped {
        return Ok(how);
    }
    let saw = saw?;
    if let Err(e) = answer(&r, &saw, &got, lost) {
        answers.push(e);
    }
    let third = saw.third;
    // What the newest writer sees now and later.
    let number = match way.commits {
        true => 11,
        false => saw.head,
    };
    let first = vec![record(FIRST)];
    let both = vec![record(FIRST), record(LATE)];
    let cover = saw.head == OLD_HEAD;
    let seen: Vec<usize> = match (way.two_hosts, &saw.records) {
        (true, l) if l.is_empty() => vec![],
        (false, l) if l.is_empty() && cover => vec![],
        (false, l) if *l == first => vec![FIRST],
        (false, l) if *l == both && call == Call::Append => vec![FIRST, LATE],
        (_, l) => {
            return Err(format!("the new writer replays {} wrong records", l.len()));
        }
    };
    let records = match way.commits {
        true => vec![],
        false => seen,
    };
    look(&r, &*third, number, &records, "the newest writer")?;

    // Its GC, and then a put of what the old one had staged.
    let mut live = ids(&r.needed());
    if way.gc == NewGc::StagedLive {
        live.extend(ids(&r.sets.staged));
    }
    if way.gc != NewGc::None {
        gc(&*third, &live)?;
    }
    progress(start, "newest-gc", &*r.shared);
    look(
        &r,
        &*third,
        number,
        &records,
        "after the GC of the newest writer",
    )?;
    // When they are dead, only the writer after the crash puts them again. So
    // nothing hides what the old call left behind.
    let again = way.gc != NewGc::StagedDead;
    if again {
        put(&*third, &r.sets.staged)?;
    }
    next_head(&*third, 12)?;
    if let Err(e) = fenced(&r, &*third) {
        answers.push(e);
    }
    drop(third);
    let Run {
        sets,
        shared,
        host2,
        old,
        old_view,
        ..
    } = r;
    old_view.end();
    drop((old, old_view));
    progress(start, "before-first-crash", &*shared);
    shared.crash();
    if way.two_hosts {
        host2.crash();
    }
    let view = View::of_host(&shared, &host2).world();
    let s = writer(lab, &view)?;
    let what = "after a crash";
    if head_number(&*s)?.0 != 12 {
        return Err(format!(
            "{what}: the head is not the one of the last commit"
        ));
    }
    if !replay(&*s)?.is_empty() {
        return Err(format!(
            "{what}: a covered record or a late one is replayed"
        ));
    }
    all_there(&*s, &sets.live, &format!("{what}: live object"))?;
    if again {
        all_there(
            &*s,
            &sets.staged,
            &format!("{what}: object that was staged"),
        )?;
    }
    if way.commits {
        all_there(&*s, &sets.hit, &format!("{what}: object that was hit"))?;
        all_there(&*s, &sets.new, &format!("{what}: new object"))?;
    }
    // A dedup hit on anything must still be good.
    for set in [&sets.live, &sets.hit, &sets.dead, &sets.staged, &sets.new] {
        put(&*s, set)?;
    }
    next_head(&*s, 13)?;
    drop(s);
    progress(start, "before-second-crash", &*shared);
    shared.crash();
    let s = writer(lab, &View::of_host(&shared, &host2).world())?;
    for set in [&sets.live, &sets.hit, &sets.dead, &sets.staged, &sets.new] {
        all_there(&*s, set, "put again and committed, after a crash")?;
    }
    progress(start, "verified-after-second-crash", &*shared);
    Ok(how)
}

/// The next call of each kind that can lose its answer does. False when there
/// is no such kind.
fn lose_answer(r: &Run) -> Check<bool> {
    let Some(f) = r.shared.faults() else {
        return Ok(false);
    };
    let mut any = false;
    for (space, op, _) in f.ops_seen() {
        let rule = FaultRule {
            space,
            op,
            fault: Fault::LostResponse,
            skip: 0,
            times: 1,
        };
        any |= f.inject(rule).is_ok();
    }
    Ok(any)
}

/// The space calls of the old call.
fn count(lab: &Lab, model: CrashModel, call: Call, way: Way) -> Check<usize> {
    let r = Run::new(lab, model, call, way)?;
    let ticket = r.ticket()?;
    if call == Call::CommitLost && !lose_answer(&r)? {
        return Ok(0);
    }
    r.old_view.watch(None);
    match r.old_call(ticket) {
        Err(e) if call != Call::CommitLost => Err(format!("{call:?}: {e}")),
        _ => Ok(r.old_view.calls().len()),
    }
}

fn each_stop(lab: &Lab, model: CrashModel, call: Call, way: Way) -> Check<Option<bool>> {
    let calls = count(lab, model, call, way)?;
    if calls == 0 {
        // Nothing of this store can lose its answer, or the call makes no
        // space call, so it cannot stop.
        return Ok(None);
    }
    let mut stopped = 0;
    let mut failures = Failures::default();
    let trace = std::env::var_os("LAB_CASES").is_some();
    for at in stops(calls, STOPS) {
        let start = Instant::now();
        if trace {
            eprintln!("LAB-OLD-WRITER start call={call:?} way={way:?} stop={at}/{calls}");
        }
        let got = one(lab, model, call, way, at);
        if trace {
            eprintln!(
                "LAB-OLD-WRITER end call={call:?} way={way:?} stop={at}/{calls} elapsed_ms={} result={got:?}",
                start.elapsed().as_millis()
            );
        }
        match got {
            Ok(how) => stopped += usize::from(how != Beside::NotStopped),
            Err(e) => failures.add(&format!("stopped at call {at} of {calls}"), e),
        }
    }
    failures.done(Some(stopped > 0))
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    let mut ways = Vec::new();
    for two_hosts in [false, true] {
        if two_hosts && model != CrashModel::AckDurable {
            continue;
        }
        for (commits, gc) in [
            (true, NewGc::StagedDead),
            (true, NewGc::StagedLive),
            (true, NewGc::None),
            (false, NewGc::StagedDead),
        ] {
            ways.push(Way {
                two_hosts,
                commits,
                gc,
            });
        }
    }
    for call in CALLS {
        for way in &ways {
            if way.gc == NewGc::StagedLive && matches!(call, Call::GcFinish | Call::WholeGc) {
                continue;
            }
            let hosts = if way.two_hosts {
                "two hosts"
            } else {
                "one host"
            };
            let more = match (way.commits, way.gc) {
                (false, _) => "no commit",
                (true, NewGc::StagedLive) => "commit, staged is live",
                (true, NewGc::StagedDead) => "commit",
                (true, NewGc::None) => "commit, no GC",
            };
            let name = format!("{call:?}, {hosts}, {more}");
            cases.add_some(&name, each_stop(lab, model, call, *way));
        }
    }
    cases.outcome()
}
