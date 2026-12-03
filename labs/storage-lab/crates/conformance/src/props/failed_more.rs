//! More cases of `failed_sync`. The top of that file says what they are.

use super::common::{
    Cases, Check, Failures, Say, all_there, feed, gc, get, head, head_number, ids, next_head,
    objects, put, record, replay, restart, weakness, writer,
};
use super::failed_sync::{Done, LEN, N, PROPERTY, script, sets};
use super::workload::{Target, faults, targets_of};
use crate::Lab;
use crate::gate::{Beside, OTHER, View, beside, stops};
use lab_facade::{
    CrashModel, Exec, Fault, GcTicket, OpenMode, Result, Session, Space, Version, World,
};
use std::sync::Arc;

pub(crate) fn add(lab: &Lab, model: CrashModel, cases: &mut Cases) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    script(&*s, &mut Done::default()).say("a run with no fault")?;
    drop(s);
    let f = faults(&world)?;
    let syncs = targets_of(f, Fault::SyncFails);
    // A later session can read what the first one only writes.
    let s = writer(lab, &world)?;
    for set in sets() {
        get(&*s, &ids(&set), Exec::Auto)?;
    }
    drop(s);
    let reads = targets_of(f, Fault::CorruptRead);
    let mut writes = targets_of(f, Fault::Transient);
    let no_change = [
        "get",
        "get_range",
        "read_at",
        "read",
        "len",
        "list",
        "head",
        "uploads",
    ];
    writes.retain(|t| !no_change.contains(&t.op) && !t.op.starts_with("sync"));
    for then in [
        Then::ReadAndCommit,
        Then::WrongReadThenPut,
        Then::WrongReadThenGc,
        Then::ErrorInGet,
    ] {
        let r = later_session(lab, model, &syncs, &reads, &writes, then);
        cases.add_some(&format!("later session, {then:?}"), r);
    }
    cases.add_some("a GC that is killed", gc_killed(lab, model, &syncs));
    let r = gc_wrong_read(lab, model, &syncs, &reads);
    cases.add_some("a GC, then a wrong read", r);
    for call in CALLS {
        let r = old_session(lab, model, call, &syncs);
        cases.add_some(&format!("old session, its {call:?} fails"), r);
        for (at, name) in [(Stops::InOpen, "an open"), (Stops::InSync, "a sync")] {
            // The sync of a barrier is the first one of a commit.
            if (at, call) == (Stops::InOpen, Call::Barrier) {
                continue;
            }
            let r = both_stop(lab, model, call, at, &syncs);
            cases.add_some(&format!("beside {name}, {call:?} fails"), r);
        }
    }
    Ok(())
}

/// What the later session does. No crash came before.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    /// It reads what is there and commits, with no put.
    ReadAndCommit,
    /// One read of its open is wrong. It puts all again and commits.
    WrongReadThenPut,
    /// One read of its open is wrong. It runs a GC and commits.
    WrongReadThenGc,
    /// All reads of objects in its open are wrong. Then a get meets an error of
    /// a write. After that it puts all again and commits.
    ErrorInGet,
}

/// The first session, whose sync fails. `None`: no sync failed.
fn first_session(
    lab: &Lab,
    world: &Arc<dyn World>,
    sync: Target,
    skip: u64,
) -> Check<Option<Done>> {
    let f = faults(world)?;
    let rule = f
        .inject(sync.rule(Fault::SyncFails, skip, 1))
        .say("inject")?;
    let mut done = Done::default();
    let Ok(s) = lab.candidate.open(world, OpenMode::Writer) else {
        return Ok(None);
    };
    let ran = script(&*s, &mut done);
    let fired = f.fired(rule);
    drop(s);
    f.clear();
    Ok((fired > 0 && ran.is_err()).then_some(done))
}

/// The fault of the later session, and how many calls stay good first.
type Extra = Option<(Target, u64)>;

/// One run. Gives how often the extra fault came, or `None` when the order did
/// not come.
fn later(
    lab: &Lab,
    model: CrashModel,
    (sync, skip): (Target, u64),
    then: Then,
    extra: Extra,
) -> Check<Option<u64>> {
    let world = lab.new_world(model);
    let Some(done) = first_session(lab, &world, sync, skip)? else {
        return Ok(None);
    };
    let f = faults(&world)?;
    let mut rule = None;
    if let (Some((target, at)), true) = (extra, then != Then::ErrorInGet) {
        let r = target.rule(Fault::CorruptRead, at, 1);
        rule = Some(f.inject(r).say("inject")?);
    }
    if then == Then::ErrorInGet {
        for (space, op) in [(Space::Blob, "get_range"), (Space::Local, "read_at")] {
            let target = Target {
                space,
                op,
                count: 0,
            };
            // Not every world has each space.
            let _ = f.inject(target.rule(Fault::CorruptRead, 0, u32::MAX));
        }
    }
    let s = lab.candidate.open(&world, OpenMode::Writer);
    let mut fired = rule.map_or(0, |r| f.fired(r));
    f.clear();
    let s = match s {
        Ok(s) => s,
        Err(e) => {
            weakness(
                PROPERTY.name,
                &format!("no open after a failed sync ({then:?}): {e}"),
            );
            return Ok(Some(fired));
        }
    };
    let all = sets();
    let (number, _) = head_number(&*s)?;
    replay(&*s)?;
    // What a barrier or a commit of the first session gave Ok for, and what
    // this session gets an Ok for.
    let mut kept: Vec<(String, Vec<Vec<u8>>)> = all[..done.sets]
        .iter()
        .map(|set| ("durable before".into(), set.clone()))
        .collect();
    let commits = |s: &dyn Session| -> Result<bool> {
        let version = s.head()?.map(|(_, v)| v);
        s.commit(version.as_ref(), &head(3)).map(|_| true)
    };
    match then {
        Then::ReadAndCommit => {
            let mut seen = Vec::new();
            for set in &all {
                let got = get(&*s, &ids(set), Exec::Auto)?;
                seen.extend(got.into_iter().flatten());
            }
            s.barrier().say("barrier of the later session")?;
            commits(&*s).say("commit of the later session")?;
            kept.push(("read and then committed".into(), seen));
        }
        Then::WrongReadThenPut | Then::ErrorInGet => {
            if let (Some((target, at)), Then::ErrorInGet) = (extra, then) {
                let r = f
                    .inject(target.rule(Fault::Transient, at, 4))
                    .say("inject")?;
                // It can give the error. Nothing is lost by that.
                for id in all.iter().flat_map(|set| ids(set)) {
                    let _ = s.get(&[id], Exec::Auto, &mut |_, _| Ok(()));
                }
                fired = f.fired(r);
                f.clear();
            }
            for set in &all {
                put(&*s, set)?;
                kept.push(("put again".into(), set.clone()));
            }
            commits(&*s).say("commit of the later session")?;
        }
        Then::WrongReadThenGc => {
            let keep: Vec<_> = all[..done.sets.max(1)]
                .iter()
                .flat_map(|s| ids(s))
                .collect();
            gc(&*s, &keep)?;
            commits(&*s).say("commit of the later session")?;
        }
    }
    drop(s);
    let s = restart(lab, &world)?;
    let (got, _) = head_number(&*s)?;
    if got != 3 {
        return Err(format!(
            "after the crash the head is {got}, not 3 (it was {number})"
        ));
    }
    for (what, set) in kept {
        all_there(&*s, &set, &format!("after the crash: lost, {what}"))?;
    }
    Ok(Some(fired))
}

fn later_session(
    lab: &Lab,
    model: CrashModel,
    syncs: &[Target],
    reads: &[Target],
    writes: &[Target],
    then: Then,
) -> Check<Option<bool>> {
    // Only a log that is never synced has no such session.
    let mut ran = false;
    let mut bad = Vec::new();
    // The failed sync of objects counts here. The log has its own cases.
    for sync in syncs {
        for skip in stops(sync.count as usize, 3) {
            let at = (*sync, skip);
            let name = format!("{:?} {} number {skip} failed", sync.space, sync.op);
            let mut one = |extra: Extra| match later(lab, model, at, then, extra) {
                Ok(r) => {
                    ran |= r.is_some();
                    r.unwrap_or(0)
                }
                Err(e) => {
                    bad.push(format!("{name}, then {extra:?}: {e}"));
                    0
                }
            };
            match then {
                Then::ReadAndCommit => {
                    one(None);
                }
                Then::WrongReadThenPut | Then::WrongReadThenGc => {
                    for read in reads {
                        for k in 0..8 {
                            if one(Some((*read, k))) == 0 {
                                break;
                            }
                        }
                    }
                }
                Then::ErrorInGet => {
                    for write in writes {
                        one(Some((*write, 0)));
                    }
                }
            }
        }
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        None => Ok(ran.then_some(true)),
    }
}

/// Makes all durable that can still become durable, as a system does at any
/// time. What a failed sync did not save stays lost.
fn write_back(world: &dyn World) -> Check {
    let f = world.faults().ok_or("no faults")?;
    if let Some(local) = world.local() {
        for name in f.names(Space::Local) {
            local.sync(&name).say("sync")?;
        }
        local.sync_dir().say("sync_dir")?;
    }
    if let Some(blobs) = world.blobs() {
        blobs.sync().say("sync")?;
    }
    if let Some(refs) = world.refs() {
        refs.sync().say("sync")?;
    }
    Ok(())
}

/// A sync of a GC fails. The next session runs the GC again and is killed at
/// any call. Then the system writes back what it has, and the power fails.
fn gc_killed(lab: &Lab, model: CrashModel, syncs: &[Target]) -> Check<Option<bool>> {
    // Large objects, so that a design can free the space inside a file. Most
    // of them live, so nothing is worth a copy.
    let live = objects(1, 6, 20_000);
    let dead = objects(2, 1, 20_000);
    let one = |sync: Target, skip: u64, at: Option<u64>| -> Check<Option<usize>> {
        let world = lab.new_world(model);
        let f = faults(&world)?;
        let s = writer(lab, &world)?;
        put(&*s, &live[..3])?;
        put(&*s, &dead)?;
        put(&*s, &live[3..])?;
        next_head(&*s, 1)?;
        f.inject(sync.rule(Fault::SyncFails, skip, 1))
            .say("inject")?;
        let failed = gc(&*s, &ids(&live)).is_err();
        f.clear();
        drop(s);
        if !failed {
            return Ok(None);
        }
        let view = View::of(&world);
        let Ok(s) = lab.candidate.open(&view.world(), OpenMode::Writer) else {
            return Ok(None);
        };
        let Some(at) = at else {
            view.watch(None);
            gc(&*s, &ids(&live))?;
            return Ok(Some(view.calls().len()));
        };
        let _ = beside(&view, at, OTHER, || gc(&*s, &ids(&live)), || view.end());
        drop(s);
        write_back(&*world)?;
        let s = restart(lab, &world)?;
        if head_number(&*s)?.0 != 1 {
            return Err("the head is lost".into());
        }
        all_there(&*s, &live, "live, after the crash")?;
        Ok(Some(0))
    };
    let mut ran = false;
    let mut bad = Vec::new();
    for sync in syncs {
        for skip in 0..3 {
            let Some(calls) = one(*sync, skip, None)? else {
                continue;
            };
            ran = true;
            for at in stops(calls, 16) {
                if let Err(e) = one(*sync, skip, Some(at)) {
                    bad.push(format!(
                        "{:?} {} number {skip} failed, killed at call {at} of {calls}: {e}",
                        sync.space, sync.op
                    ));
                }
            }
        }
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        None => Ok(ran.then_some(true)),
    }
}

/// A sync of a GC that can move objects fails. One read of the next open is
/// wrong. That session runs a GC and commits.
fn gc_wrong_read(
    lab: &Lab,
    model: CrashModel,
    syncs: &[Target],
    reads: &[Target],
) -> Check<Option<bool>> {
    // Gives how often the wrong read came, or `None` when no sync failed.
    let one = |n: usize, sync: Target, skip: u64, read: Target, k: u64| -> Check<Option<u64>> {
        let [live, dead] = [1, 2].map(|k| objects(k, n, LEN));
        let world = lab.new_world(model);
        let f = faults(&world)?;
        let s = writer(lab, &world)?;
        for i in 0..n {
            put(&*s, &live[i..=i])?;
            put(&*s, &dead[i..=i])?;
        }
        next_head(&*s, 1)?;
        f.inject(sync.rule(Fault::SyncFails, skip, 1))
            .say("inject")?;
        let failed = gc(&*s, &ids(&live)).is_err();
        drop(s);
        f.clear();
        if !failed {
            return Ok(None);
        }
        let rule = f
            .inject(read.rule(Fault::CorruptRead, k, 1))
            .say("inject")?;
        let s = lab.candidate.open(&world, OpenMode::Writer);
        let fired = f.fired(rule);
        f.clear();
        if let Ok(s) = s {
            let version = s.head().say("head")?.map(|(_, v)| v);
            // A GC that finds the failed sync may refuse to go on.
            if gc(&*s, &ids(&live)).is_ok() {
                s.commit(version.as_ref(), &head(2)).say("commit")?;
            }
        }
        let s = restart(lab, &world)?;
        all_there(&*s, &live, "live, after the crash")?;
        Ok(Some(fired))
    };
    let mut ran = false;
    let mut bad = Vec::new();
    for sync in syncs {
        for skip in 0..3 {
            for read in reads {
                // With one object, the copy has nothing that is good already.
                for (n, k) in (0..16).map(|k| ([1, N][k / 8], k as u64 % 8)) {
                    match one(n, *sync, skip, *read, k) {
                        Ok(None) | Ok(Some(0)) => {}
                        Ok(_) => ran = true,
                        Err(e) => bad.push(format!(
                            "{:?} {} number {skip} failed, read number {k} of {:?} was wrong: {e}",
                            sync.space, sync.op, read.space
                        )),
                    }
                }
            }
        }
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        None => Ok(ran.then_some(true)),
    }
}

/// A call of the old session that can sync.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Call {
    Fsync,
    Barrier,
    Commit,
    Gc,
}

const CALLS: [Call; 4] = [Call::Fsync, Call::Barrier, Call::Commit, Call::Gc];

/// The old session and what it needs for its call.
struct Old {
    world: Arc<dyn World>,
    view: Arc<View>,
    s: Arc<dyn Session>,
    version: Version,
    ticket: GcTicket,
    live: Vec<Vec<u8>>,
}

impl Old {
    fn new(lab: &Lab, model: CrashModel) -> Check<Self> {
        let world = lab.new_world(model);
        let view = View::of(&world);
        let s = writer(lab, &view.world())?;
        let [live, dead, own] = [1, 2, 3].map(|k| objects(k, N, LEN));
        for i in 0..N {
            put(&*s, &live[i..=i])?;
            put(&*s, &dead[i..=i])?;
        }
        let version = s.commit(None, &head(1)).say("commit")?;
        s.log_append(&record(0)).say("log_append")?;
        s.fsync().say("fsync")?;
        let ticket = s.gc_begin().say("gc_begin")?;
        feed(&*s, ticket, &ids(&live)).say("gc_feed")?;
        // Something for each sync to save.
        put(&*s, &own)?;
        s.log_append(&record(1)).say("log_append")?;
        Ok(Old {
            world,
            view,
            s,
            version,
            ticket,
            live,
        })
    }

    fn call(&self, call: Call) -> Result<()> {
        match call {
            Call::Fsync => self.s.fsync(),
            Call::Barrier => self.s.barrier(),
            Call::Commit => self.s.commit(Some(&self.version), &head(2)).map(drop),
            Call::Gc => self.s.gc_finish(self.ticket, Exec::Auto).map(drop),
        }
    }

    /// Where the old call stops, and the sync that fails then: before the call
    /// each one, and at some of its syncs that one.
    fn stops(lab: &Lab, model: CrashModel, call: Call, syncs: &[Target]) -> Check<Vec<At>> {
        let old = Old::new(lab, model)?;
        old.view.watch(None);
        old.call(call).say("the call")?;
        let calls = old.view.calls();
        let of = |n: usize| syncs.iter().find(|t| (t.space, t.op) == calls[n]);
        let all: Vec<At> = (0..calls.len())
            .filter_map(|n| Some((n as u64, *of(n)?)))
            .collect();
        let mut at: Vec<At> = syncs.iter().map(|t| (0, *t)).collect();
        at.extend(stops(all.len(), 3).into_iter().map(|n| all[n as usize]));
        Ok(at)
    }
}

/// A call of the old session, and the sync that fails.
type At = (u64, Target);

/// What the new writer gets an Ok for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Promise {
    Fsync,
    Barrier,
    Commit,
}

/// Objects and records of the new writer.
fn new_work(s: &dyn Session) -> Check {
    for set in objects(5, N, LEN).chunks(1) {
        put(s, set)?;
    }
    s.log_append(&record(5)).say("log_append").map(drop)
}

/// The new writer syncs, the power fails, and what it got an Ok for is there.
fn promise(lab: &Lab, old: &Old, s: Arc<dyn Session>, what: Promise) -> Check {
    let number = head_number(&*s)?.0;
    let done = sync(&*s, what);
    kept(lab, old, s, what, number, done)
}

fn sync(s: &dyn Session, what: Promise) -> Result<()> {
    match what {
        Promise::Fsync => s.fsync(),
        Promise::Barrier => s.barrier(),
        Promise::Commit => {
            let version = s.head()?.map(|(_, v)| v);
            s.commit(version.as_ref(), &head(5)).map(drop)
        }
    }
}

/// The check. `number` is the head that the new writer saw.
fn kept(
    lab: &Lab,
    old: &Old,
    s: Arc<dyn Session>,
    what: Promise,
    number: usize,
    done: Result<()>,
) -> Check {
    let epoch = s.epoch();
    drop(s);
    let ok = match done {
        Ok(()) => true,
        Err(e) => {
            weakness(
                PROPERTY.name,
                &format!("a failed sync of an old session stops the {what:?} of the new one: {e}"),
            );
            false
        }
    };
    let s = restart(lab, &old.world)?;
    if ok && what != Promise::Fsync && s.epoch() == epoch {
        weakness(
            PROPERTY.name,
            "the epoch of a writer that had an Ok comes again after a crash",
        );
    }
    let now = head_number(&*s)?.0;
    let new = objects(5, N, LEN);
    let right = match (what, ok) {
        (Promise::Commit, true) => now == 5,
        _ => now == number || now == 1 || now == 5,
    };
    if !right {
        return Err(format!(
            "after the crash the head is {now}, {what:?} gave Ok"
        ));
    }
    all_there(&*s, &old.live, "live, after the crash")?;
    if ok && what != Promise::Fsync {
        all_there(
            &*s,
            &new,
            &format!("lost after the {what:?} of the new writer"),
        )?;
    }
    if ok && what == Promise::Fsync && now != 5 && !replay(&*s)?.contains(&record(5)) {
        return Err("a record is lost after the fsync of the new writer".into());
    }
    let record = match now {
        1 if !replay(&*s)?.contains(&record(0)) => {
            Err("a record of the old session is lost, its fsync gave Ok".to_string())
        }
        _ => Ok(()),
    };
    let last = last_writer(lab, old, s, ok && what != Promise::Fsync);
    match (record, last) {
        (Err(a), Err(b)) => Err(format!("{a} // {b}")),
        (a, b) => a.and(b),
    }
}

/// One more writer opens, commits and ends. `kept`: the objects of the new
/// writer must stay.
fn last_writer(lab: &Lab, old: &Old, s: Arc<dyn Session>, kept: bool) -> Check {
    let new = objects(5, N, LEN);
    // Another writer, whose objects must not be taken for others.
    // They are few, so that nothing that the new writer stored looks like it.
    let last = objects(6, 2, LEN / 4);
    for set in last.chunks(1) {
        put(&*s, set)?;
    }
    next_head(&*s, 6)?;
    drop(s);
    let s = restart(lab, &old.world)?;
    if head_number(&*s)?.0 != 6 {
        return Err("the last head is lost".into());
    }
    all_there(&*s, &last, "committed by the last writer")?;
    if kept {
        all_there(&*s, &new, "the new writer, after the last one")?;
    }
    all_there(&*s, &old.live, "live, at the end")
}

const PROMISES: [Promise; 3] = [Promise::Fsync, Promise::Barrier, Promise::Commit];

/// The old call stops. A new writer opens and writes. Then the old call goes
/// on, and its next sync fails. It ends before the new writer syncs.
fn old_session(lab: &Lab, model: CrashModel, call: Call, syncs: &[Target]) -> Check<Option<bool>> {
    let one = |sync: Target, at: u64, what: Promise| -> Check<bool> {
        let old = Old::new(lab, model)?;
        let f = faults(&old.world)?;
        let (_, new, how) = beside(
            &old.view,
            at,
            OTHER,
            || old.call(call),
            || -> Check<Arc<dyn Session>> {
                let s = writer(lab, &View::of(&old.world).world())?;
                replay(&*s)?;
                new_work(&*s)?;
                f.inject(sync.rule(Fault::SyncFails, 0, 1)).say("inject")?;
                Ok(s)
            },
        );
        f.clear();
        let s = new?;
        if how == Beside::NotStopped {
            return Ok(false);
        }
        promise(lab, &old, s, what)?;
        Ok(true)
    };
    let mut ran = false;
    let mut bad = Vec::new();
    let mut counts = Vec::new();
    for (at, sync) in Old::stops(lab, model, call, syncs)? {
        for what in PROMISES {
            match one(sync, at, what) {
                Ok(r) => ran |= r,
                Err(e) => bad.push(format!(
                    "{:?} {} of the old session, stopped at call {at}: {e}",
                    sync.space, sync.op
                )),
            }
        }
        counts.push(at);
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        // A call with no space call at all needs no sync.
        None => Ok((ran || !counts.is_empty()).then_some(true)),
    }
}

/// What the new writer does when it stops.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stops {
    InOpen,
    InSync,
}

/// The new writer, up to its stop.
fn begin(lab: &Lab, view: &Arc<View>, at: Stops) -> Check<Option<Arc<dyn Session>>> {
    if at == Stops::InOpen {
        return Ok(None);
    }
    let s = writer(lab, &view.world())?;
    replay(&*s)?;
    new_work(&*s)?;
    Ok(Some(s))
}

/// The new writer and what its sync gave, when it made one.
type New = (Arc<dyn Session>, Option<Result<()>>);

/// The call that stops.
fn act(lab: &Lab, view: &Arc<View>, s: Option<Arc<dyn Session>>, what: Promise) -> Result<New> {
    Ok(match s {
        None => (lab.candidate.open(&view.world(), OpenMode::Writer)?, None),
        Some(s) => {
            let done = sync(&*s, what);
            (s, Some(done))
        }
    })
}

/// The old call stops at `at`, and the new writer at `new_at`. Then the old
/// call goes on, its next sync fails, and it ends. Then the new writer goes on.
fn both_stop_once(
    lab: &Lab,
    model: CrashModel,
    (call, at): (Call, u64),
    (stops, new_at): (Stops, u64),
    target: Target,
    what: Promise,
) -> Check<bool> {
    let old = Old::new(lab, model)?;
    let f = faults(&old.world)?;
    let view = View::of(&old.world);
    let mut number = 1;
    let got = std::thread::scope(|sc| -> Check<Option<New>> {
        let a = sc.spawn(|| {
            old.view.watch(Some(at));
            old.call(call)
        });
        if !old.view.wait(&|| a.is_finished()) {
            return Ok(None);
        }
        let s = begin(lab, &view, stops).and_then(|s| {
            if let Some(s) = &s {
                number = head_number(&**s)?.0;
            }
            Ok(s)
        });
        let s = match s {
            Ok(s) => s,
            Err(e) => {
                old.view.release();
                return Err(e);
            }
        };
        let b = sc.spawn(|| {
            view.watch(Some(new_at));
            act(lab, &view, s, what)
        });
        let stopped = view.wait(&|| b.is_finished());
        let rule = f.inject(target.rule(Fault::SyncFails, 0, 1));
        old.view.release();
        let _ = a.join().expect("the old call ends");
        let fired = rule.as_ref().map_or(0, |r| f.fired(*r));
        f.clear();
        view.release();
        let b = b.join().expect("the new writer ends");
        match b {
            Ok(s) if stopped && fired > 0 => Ok(Some(s)),
            Ok(_) => Ok(None),
            Err(e) => {
                weakness(
                    PROPERTY.name,
                    &format!("a failed sync of an old session stops an open: {e}"),
                );
                Ok(None)
            }
        }
    })?;
    match got {
        None => return Ok(false),
        Some((s, Some(done))) => kept(lab, &old, s, what, number, done)?,
        Some((s, None)) => {
            replay(&*s)?;
            new_work(&*s)?;
            promise(lab, &old, s, what)?;
        }
    }
    Ok(true)
}

fn both_stop(
    lab: &Lab,
    model: CrashModel,
    call: Call,
    at: Stops,
    syncs: &[Target],
) -> Check<Option<bool>> {
    let mut ran = false;
    let mut bad = Failures::default();
    let old_at = Old::stops(lab, model, call, syncs)?;
    let promises: &[Promise] = match call {
        Call::Fsync => &[Promise::Fsync],
        _ => &[Promise::Barrier, Promise::Commit],
    };
    for what in promises.iter().copied() {
        let count = {
            let old = Old::new(lab, model)?;
            let view = View::of(&old.world);
            let s = begin(lab, &view, at)?;
            view.watch(None);
            let _ = act(lab, &view, s, what);
            view.calls().len()
        };
        let most = match call {
            Call::Commit | Call::Fsync => 32,
            _ => 8,
        };
        for new_at in stops(count, most) {
            for (old_at, target) in &old_at {
                let old = (call, *old_at);
                match both_stop_once(lab, model, old, (at, new_at), *target, what) {
                    Ok(r) => ran |= r,
                    Err(e) => {
                        let run = format!(
                            "{:?} {} of the old session, stopped at call {old_at}, the new one at call {new_at} of {count}",
                            target.space, target.op
                        );
                        bad.add(&run, e);
                    }
                }
            }
        }
    }
    // A design can refuse the sync, or the open, each time.
    bad.done(ran.then_some(true))
}
