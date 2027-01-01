//! Two calls of one session at the same time, with no fault.
//!
//! - `fsync beside fsync`: one thread stops inside its fsync, at each space
//!   call. Another one appends and syncs. When it got Ok, the power fails, and
//!   its record must be there. The same for barrier and commit.
//! - `gc_begin during gc_finish`: the GC that ends stops at each space call.
//!   Another GC starts, and the first one is dropped. No object that the first
//!   GC had to keep may go, and the second GC works.
//! - `two GCs and a new writer`: the first GC stops, a second one of the same
//!   session replaces it and goes on as far as it can. The first one goes on to
//!   a change, and stops again. The removal of the second one is on its way.
//!   Now a new writer opens, hits the dead objects and commits. Then the rest
//!   goes on. The new writer loses nothing.

use super::common::{
    Cases, Check, Say, all_go, all_there, feed, head, head_number, ids, next_head, objects, put,
    record, replay, restart, writer,
};
use crate::gate::{Beside, SAME, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, ErrorKind, Exec, Result, Session, get_all};

pub(crate) const PROPERTY: Property = Property {
    name: "calls_at_once",
    rule: "A sync that returns Ok beside a sync that still runs has saved its own data; a GC that another gc_begin dropped removes nothing that it had to keep, and two GCs take nothing from a newer writer",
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

/// An AckDurable blob store may acknowledge log_append durably and perform
/// no space operation at all in fsync. Such a call cannot be stopped at a
/// space boundary. Exercise concurrent invocations instead, and end their
/// view before dropping the session, so cleanup cannot save an acknowledged
/// record. Only this real-storage, zero-space-call case uses this path.
fn concurrent_no_io_fsyncs(lab: &Lab, model: CrashModel, late: bool) -> Check<bool> {
    let world = lab.new_world(model);
    if model != CrashModel::AckDurable || world.faults().is_some() || world.blobs().is_none() {
        return Ok(false);
    }
    let view = View::of(&world);
    let s = writer(lab, &view.world())?;
    put(&*s, &objects(1, N, LEN))?;
    s.log_append(&record(90)).say("log_append")?;
    next_head(&*s, 1)?;
    prepare(&*s, Call::Fsync, 0)?;
    if !late {
        prepare(&*s, Call::Fsync, 1)?;
    }
    let start = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            view.watch(None);
            start.wait();
            (s.fsync(), view.calls())
        });
        let second = scope.spawn(|| -> Check {
            start.wait();
            if late {
                prepare(&*s, Call::Fsync, 1)?;
            }
            s.fsync().say("second fsync")
        });
        let first = first.join().map_err(|_| "first fsync panicked".to_string())?;
        let second = second.join().map_err(|_| "second fsync panicked".to_string())?;
        Ok::<_, String>((first, second))
    })?;
    first.0.say("first fsync")?;
    second?;
    if !first.1.is_empty() {
        return Err("the no-space-call fsync unexpectedly accessed storage".into());
    }
    view.end();
    drop(s);
    let s = restart(lab, &world)?;
    let (number, _) = head_number(&*s)?;
    if number != 1 {
        return Err("the committed head changed across fsyncs".into());
    }
    let records = replay(&*s)?;
    for i in 0..2 {
        if !records.contains(&record(i)) {
            return Err(format!("call {i}: the record is lost after its fsync"));
        }
    }
    all_there(&*s, &objects(1, N, LEN), "committed before")?;
    Ok(true)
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
                if calls == 0 && pair == (Fsync, Fsync) {
                    return concurrent_no_io_fsyncs(lab, model, late);
                }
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
    cases.add("two GCs and a new writer", gcs_and_writer(lab, model));
    cases.outcome()
}

/// What can publish something or take something away.
const CHANGES: [&str; 5] = ["cas", "rename", "put", "upload_complete", "create"];
/// What takes something away.
const REMOVES: &[&str] = &["delete", "remove", "punch"];

/// One run. Gives if the first GC stopped. `None` for `at`: the count of its
/// calls.
fn gcs_then_writer(
    lab: &Lab,
    model: CrashModel,
    at: Option<u64>,
    again: &'static [&'static str],
) -> Check<(bool, usize)> {
    let world = lab.new_world(model);
    let first = View::of(&world);
    let twice = View::of(&first.world());
    let second = View::of(&twice.world());
    let s = writer(lab, &second.world())?;
    let [live, dead] = [1, 2].map(|k| objects(k, N, LEN));
    for set in [&live, &dead] {
        for d in set.chunks(1) {
            put(&*s, d)?;
        }
    }
    next_head(&*s, 1)?;
    let old = s.gc_begin().say("gc_begin")?;
    feed(&*s, old, &ids(&live)).say("gc_feed")?;
    let Some(at) = at else {
        first.watch(None);
        s.gc_finish(old, Exec::Auto).say("gc_finish")?;
        return Ok((false, first.calls().len()));
    };
    let new = std::thread::scope(|sc| -> Check<Option<_>> {
        let a = sc.spawn(|| {
            first.watch(Some(at));
            twice.watch_ops(again);
            s.gc_finish(old, Exec::Auto).map(drop)
        });
        // It can meet the second stop first.
        let start = std::time::Instant::now();
        let stopped = first.wait(&|| a.is_finished() || start.elapsed() > SAME);
        let b = sc.spawn(|| -> Result<()> {
            let t = s.gc_begin()?;
            feed(&*s, t, &ids(&live))?;
            second.watch_ops(REMOVES);
            s.gc_finish(t, Exec::Auto).map(drop)
        });
        let wait = |view: &View, ended: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            view.wait(&|| ended() || start.elapsed() > SAME / 2)
        };
        wait(&second, &|| b.is_finished());
        first.release();
        wait(&twice, &|| a.is_finished());
        wait(&second, &|| b.is_finished());
        let new = writer(lab, &world).and_then(|n| {
            put(&*n, &dead)?;
            next_head(&*n, 2)?;
            Ok(n)
        });
        second.release();
        // It lands now, or it waits for the first one.
        wait(&second, &|| b.is_finished());
        twice.release();
        // The older calls can give any error now.
        let _ = b.join().expect("the second GC ends");
        let _ = a.join().expect("the first GC ends");
        Ok(stopped.then_some(new?))
    })?;
    let Some(new) = new else {
        return Ok((false, 0));
    };
    all_there(&*new, &live, "live, for the new writer")?;
    all_there(&*new, &dead, "committed by the new writer")?;
    drop((new, s));
    let s = restart(lab, &world)?;
    all_there(&*s, &live, "live, after a crash")?;
    all_there(&*s, &dead, "committed by the new writer, after a crash")?;
    Ok((true, 0))
}

fn gcs_and_writer(lab: &Lab, model: CrashModel) -> Check<bool> {
    let (_, calls) = gcs_then_writer(lab, model, None, &[])?;
    let mut ran = false;
    let mut bad = Vec::new();
    for at in stops(calls, 6) {
        for op in CHANGES.chunks(1) {
            let op: &'static [&'static str] = match op[0] {
                "cas" => &["cas"],
                "rename" => &["rename"],
                "put" => &["put"],
                "upload_complete" => &["upload_complete"],
                _ => &["create"],
            };
            match gcs_then_writer(lab, model, Some(at), op) {
                Ok((stopped, _)) => ran |= stopped,
                Err(e) => bad.push(format!(
                    "stopped at call {at} of {calls}, then at {op:?}: {e}"
                )),
            }
        }
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        None => Ok(ran),
    }
}
