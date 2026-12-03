//! A process is killed at any space call. The machine goes on, so a change
//! that had no sync is still there for the next process. Then the power fails.
//!
//! The next writer must not take such a change for durable: what was durable
//! before must not go for a copy that is not durable.

use super::common::{
    Cases, Check, Say, all_there, feed, gc, head, head_number, ids, next_head, objects, put,
    record, replay, writer,
};
use crate::gate::{Beside, OTHER, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Exec, Result, Session};

pub(crate) const PROPERTY: Property = Property {
    name: "killed_process",
    rule: "A process that is killed at any space call, then a new writer with no crash, its GC or its dedup hits, then a crash: nothing that has an Ok is lost",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

const N: usize = 6;
const LEN: usize = 500;
const STOPS: usize = 100;
const RECORDS: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Call {
    /// A GC that can move live objects.
    Gc,
    PutAndCommit,
    AppendAndFsync,
    Open,
}

const CALLS: [Call; 4] = [
    Call::Gc,
    Call::PutAndCommit,
    Call::AppendAndFsync,
    Call::Open,
];

/// What the next writer does before the power fails.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    /// A GC, and nothing more.
    Gc,
    /// It puts all objects again and commits.
    PutAndCommit,
    /// A GC, then it puts all objects again and commits.
    Both,
    /// Nothing.
    Nothing,
}

const THENS: [Then; 4] = [Then::Gc, Then::PutAndCommit, Then::Both, Then::Nothing];

struct Sets {
    live: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
    new: Vec<Vec<u8>>,
}

fn call(
    lab: &Lab,
    view: &std::sync::Arc<View>,
    s: &dyn Session,
    call: Call,
    sets: &Sets,
) -> Result<()> {
    match call {
        Call::Gc => {
            let t = s.gc_begin()?;
            feed(s, t, &ids(&sets.live))?;
            s.gc_finish(t, Exec::Auto).map(drop)
        }
        Call::PutAndCommit => {
            let slices: Vec<&[u8]> = sets.new.iter().map(Vec::as_slice).collect();
            lab_facade::put_all(s, &slices, &mut Vec::new())?;
            let version = s.head()?.map(|(_, v)| v);
            s.commit(version.as_ref(), &head(2)).map(drop)
        }
        Call::AppendAndFsync => {
            s.log_append(&record(RECORDS))?;
            s.fsync()
        }
        Call::Open => lab
            .candidate
            .open(&view.world(), lab_facade::OpenMode::Writer)
            .map(drop),
    }
}

/// One run. `None`: count the calls.
fn one(
    lab: &Lab,
    model: CrashModel,
    what: Call,
    then: Then,
    at: Option<u64>,
) -> Check<(Beside, usize)> {
    let world = lab.new_world(model);
    let view = View::of(&world);
    let sets = Sets {
        live: objects(1, N, LEN),
        dead: objects(2, N, LEN),
        new: objects(3, N, LEN),
    };
    let s = writer(lab, &view.world())?;
    for (a, b) in sets.live.chunks(1).zip(sets.dead.chunks(1)) {
        put(&*s, a)?;
        put(&*s, b)?;
    }
    next_head(&*s, 1)?;
    for n in 0..RECORDS {
        s.log_append(&record(n)).say("log_append")?;
    }
    s.fsync().say("fsync")?;
    let Some(at) = at else {
        view.watch(None);
        call(lab, &view, &*s, what, &sets).say("the call")?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (_, (), how) = beside(
        &view,
        at,
        OTHER,
        || call(lab, &view, &*s, what, &sets),
        || view.end(),
    );
    drop(s);
    if how == Beside::NotStopped {
        return Ok((how, 0));
    }

    // The next process. The machine did not crash.
    let next = View::of(&world).world();
    let s = writer(lab, &next)?;
    let (number, _) = head_number(&*s)?;
    if number != 1 && !(number == 2 && what == Call::PutAndCommit) {
        return Err(format!("the next writer sees the head {number}"));
    }
    all_there(&*s, &sets.live, "the next writer: live")?;
    let seen = replay(&*s)?;
    let mut want: Vec<Vec<u8>> = match number {
        1 => (0..RECORDS).map(record).collect(),
        _ => vec![],
    };
    if what == Call::AppendAndFsync && seen.len() > want.len() {
        want.push(record(RECORDS));
    }
    if seen != want {
        return Err("the replay of the next writer is wrong".into());
    }
    let mut keep = ids(&sets.live);
    if number == 2 {
        all_there(&*s, &sets.new, "the next writer: the head needs it")?;
        keep.extend(ids(&sets.new));
    }
    if matches!(then, Then::Gc | Then::Both) {
        gc(&*s, &keep)?;
        all_there(&*s, &sets.live, "after the GC of the next writer")?;
    }
    let committed = matches!(then, Then::PutAndCommit | Then::Both);
    if committed {
        for set in [&sets.live, &sets.dead, &sets.new] {
            put(&*s, set)?;
        }
        next_head(&*s, 3)?;
    } else {
        // The records that the next writer replayed are safe after its fsync.
        s.fsync().say("fsync")?;
    }
    drop(s);
    world.crash();
    let s = writer(lab, &View::of(&world).world())?;
    let last = if committed { 3 } else { number };
    let (got, _) = head_number(&*s)?;
    // The head of a commit with no answer can go in the crash.
    let no_answer = !committed && number == 2 && got == 1;
    if got != last && !no_answer {
        return Err(format!("after the crash the head is {got}, not {last}"));
    }
    all_there(&*s, &sets.live, "after the crash: live")?;
    if committed {
        all_there(&*s, &sets.dead, "after the crash: put again")?;
        all_there(&*s, &sets.new, "after the crash: put again (new)")?;
    } else if got == 2 {
        all_there(&*s, &sets.new, "after the crash: the head needs it")?;
    }
    let after = replay(&*s)?;
    let right = match (committed, no_answer) {
        (true, _) => after.is_empty(),
        (_, true) => after.len() >= RECORDS,
        _ => after == seen,
    };
    if !right {
        return Err(format!(
            "after the crash {} records are replayed, {} were there",
            after.len(),
            seen.len()
        ));
    }
    Ok((how, 0))
}

fn each_stop(lab: &Lab, model: CrashModel, what: Call, then: Then) -> Check<bool> {
    let (_, calls) = one(lab, model, what, then, None)?;
    let mut stopped = 0;
    for at in stops(calls, STOPS) {
        let (how, _) = one(lab, model, what, then, Some(at))
            .map_err(|e| format!("killed at call {at} of {calls}: {e}"))?;
        stopped += usize::from(how != Beside::NotStopped);
    }
    Ok(stopped > 0)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    for what in CALLS {
        for then in THENS {
            cases.add(
                &format!("{what:?}, then {then:?}"),
                each_stop(lab, model, what, then),
            );
        }
    }
    cases.outcome()
}
