//! Two calls of one session at the same time, with no fault.
//!
//! - `fsync beside fsync`: one thread stops inside its fsync, at each space
//!   call. Another one appends and syncs. When it got Ok, the power fails, and
//!   its record must be there. The same for barrier and commit.
//! - `gc_begin during gc_finish`: the GC that ends stops at each space call.
//!   Another GC starts, and the first one is dropped. No object that the first
//!   GC had to keep may go, and the second GC works.

use super::common::{
    Cases, Check, Say, all_go, all_there, feed, head, head_number, ids, next_head, objects, put,
    record, replay, restart, writer,
};
use crate::gate::{Beside, SAME, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, ErrorKind, Exec, Result, Session, get_all};

pub(crate) const PROPERTY: Property = Property {
    name: "calls_at_once",
    rule: "A sync that returns Ok beside a sync that still runs has saved its own data; a GC that another gc_begin dropped removes nothing that it had to keep",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 6;
const LEN: usize = 400;
const STOPS: usize = 24;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Call {
    Fsync,
    Barrier,
    Commit,
}

/// The records and the objects of the two threads.
fn prepare(s: &dyn Session, call: Call, i: usize) -> Check {
    match call {
        Call::Fsync => s.log_append(&record(i)).say("log_append").map(drop),
        _ => put(s, &objects(10 + i as u64, N, LEN)),
    }
}

fn sync(s: &dyn Session, call: Call, i: usize) -> Result<()> {
    match call {
        Call::Fsync => s.fsync(),
        Call::Barrier => s.barrier(),
        Call::Commit => {
            let version = s.head()?.map(|(_, v)| v);
            s.commit(version.as_ref(), &head(2 + i)).map(drop)
        }
    }
}

/// `late`: the second thread writes when the first one is stopped. A commit
/// that covers the whole log came before.
fn two_syncs(
    lab: &Lab,
    model: CrashModel,
    (a, b): (Call, Call),
    late: bool,
    at: Option<u64>,
) -> Check<(Beside, usize)> {
    let world = lab.new_world(model);
    let view = View::of(&world);
    let s = writer(lab, &view.world())?;
    put(&*s, &objects(1, N, LEN))?;
    s.log_append(&record(90)).say("log_append")?;
    next_head(&*s, 1)?;
    prepare(&*s, a, 0)?;
    if !late {
        prepare(&*s, b, 1)?;
    }
    let Some(at) = at else {
        view.watch(None);
        sync(&*s, a, 0).say("the call")?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (first, second, how) = beside(
        &view,
        at,
        SAME,
        || sync(&*s, a, 0),
        || {
            // The second thread writes while the first one syncs.
            let first = match late {
                true => prepare(&*s, b, 1),
                false => Ok(()),
            };
            let got = first.and_then(|()| sync(&*s, b, 1).say("the second call"));
            // The power fails now. The first one is still stopped, or the
            // second one has waited for it.
            view.end();
            got
        },
    );
    drop(s);
    let s = restart(lab, &world)?;
    let (number, _) = head_number(&*s)?;
    let ok = [(a, first.is_ok()), (b, second.is_ok())];
    // Of two commits one can lose, and the other one can be stopped.
    if (a, b) != (Call::Commit, Call::Commit) {
        second?;
    }
    // An Ok is a promise in each run, also when the second call waited.
    for (i, (call, ok)) in ok.into_iter().enumerate() {
        if !ok {
            continue;
        }
        let own = objects(10 + i as u64, N, LEN);
        match call {
            Call::Fsync => {
                // A record that a commit covers is not replayed.
                if number == 1 && !replay(&*s)?.contains(&record(i)) {
                    return Err(format!("call {i}: the record is lost after its fsync"));
                }
            }
            Call::Barrier => all_there(&*s, &own, &format!("call {i}: lost after its barrier"))?,
            Call::Commit => {
                let other = i == 0 && number == 3 && b == Call::Commit;
                if number != 2 + i && !other {
                    return Err(format!("call {i}: the head is lost after its commit"));
                }
                all_there(&*s, &own, &format!("call {i}: lost after its commit"))?;
            }
        }
    }
    all_there(&*s, &objects(1, N, LEN), "committed before")?;
    Ok((how, 0))
}

fn sync_cases(lab: &Lab, model: CrashModel, cases: &mut Cases) {
    use Call::{Barrier, Commit, Fsync};
    for pair in [
        (Fsync, Fsync),
        (Barrier, Barrier),
        (Commit, Barrier),
        (Barrier, Commit),
        (Commit, Commit),
        (Commit, Fsync),
    ] {
        for late in [false, true] {
            let name = format!("{:?} beside {:?}, writes late {late}", pair.1, pair.0);
            let run = || -> Check<bool> {
                let (_, calls) = two_syncs(lab, model, pair, late, None)?;
                let mut stopped = 0;
                for at in stops(calls, STOPS) {
                    let (how, _) = two_syncs(lab, model, pair, late, Some(at))
                        .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
                    stopped += usize::from(how != Beside::NotStopped);
                }
                Ok(stopped > 0)
            };
            cases.add(&name, run());
        }
    }
}

/// Gives how it ran, and the calls of the gc_finish.
fn two_gcs(lab: &Lab, model: CrashModel, at: Option<u64>, commit: bool) -> Check<(Beside, usize)> {
    let world = lab.new_world(model);
    let view = View::of(&world);
    let s = writer(lab, &view.world())?;
    let [live, hit, read, dead] = [1, 2, 3, 4].map(|k| objects(k, N, LEN));
    for i in 0..N {
        for set in [&live, &hit, &read, &dead] {
            put(&*s, &set[i..=i])?;
        }
    }
    next_head(&*s, 1)?;
    let first = s.gc_begin().say("gc_begin")?;
    // The first GC must keep these two sets.
    put(&*s, &hit)?;
    let mut found = 0;
    get_all(&*s, &ids(&read), Exec::Auto, &mut |_, d| {
        found += usize::from(d.is_some());
        Ok(())
    })
    .say("get")?;
    if found != N {
        return Err("a get finds not all objects".into());
    }
    feed(&*s, first, &ids(&live)).say("gc_feed")?;
    let Some(at) = at else {
        view.watch(None);
        s.gc_finish(first, Exec::Auto).say("gc_finish")?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (ended, second, how) = beside(
        &view,
        at,
        SAME,
        || s.gc_finish(first, Exec::Auto).map(drop),
        || s.gc_begin(),
    );
    let second = second.say("the second gc_begin")?;
    match ended {
        Err(e) if e.kind != ErrorKind::NotFound => {
            return Err(format!("the dropped gc_finish gave {e}"));
        }
        _ => {}
    }
    for (set, what) in [(&live, "live"), (&hit, "put again"), (&read, "read")] {
        all_there(&*s, set, &format!("kept by the first GC: {what}"))?;
    }
    // Now the second GC has all in its live set.
    let mut keep = ids(&live);
    keep.extend(ids(&hit));
    keep.extend(ids(&read));
    feed(&*s, second, &keep).say("the second gc_feed")?;
    s.gc_finish(second, Exec::Auto)
        .say("the second gc_finish")?;
    if commit {
        next_head(&*s, 2)?;
    } else {
        s.barrier().say("barrier")?;
    }
    all_go(&*s, &keep, &dead, "dead")?;
    drop(s);
    let s = restart(lab, &world)?;
    for (set, what) in [(&live, "live"), (&hit, "put again"), (&read, "read")] {
        all_there(&*s, set, &format!("after a crash: {what}"))?;
    }
    Ok((how, 0))
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    sync_cases(lab, model, &mut cases);
    for commit in [false, true] {
        let run = || -> Check<bool> {
            let (_, calls) = two_gcs(lab, model, None, commit)?;
            let mut stopped = 0;
            for at in stops(calls, STOPS) {
                let (how, _) = two_gcs(lab, model, Some(at), commit)
                    .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
                stopped += usize::from(how != Beside::NotStopped);
            }
            Ok(stopped > 0)
        };
        cases.add(
            &format!("gc_begin during gc_finish, commit {commit}"),
            run(),
        );
    }
    cases.outcome()
}
