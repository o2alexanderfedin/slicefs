//! Every changing call of an older epoch gives CasConflict and changes
//! nothing; after a crash the new epoch wins.

use super::common::{
    Check, Say, head, ids, objects, outcome, put, replay, restart, scan, sorted, writer,
};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, ErrorKind, Exec, GcTicket, HeadRecord, ObjId, OpenMode, Result, SeededSource,
    Session, Version, World,
};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "fencing",
    rule: "Every changing call of an older epoch gives CasConflict and changes nothing; after a crash the new epoch wins",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// The number of a head that must never be published.
const NEVER: usize = 9_000;

/// All that a session can see.
#[derive(PartialEq)]
struct Seen {
    ids: Vec<ObjId>,
    head: Option<(HeadRecord, Version)>,
    records: Vec<Vec<u8>>,
}

fn seen(s: &dyn Session) -> Check<Seen> {
    Ok(Seen {
        ids: sorted(scan(s, 100)?),
        head: s.head().say("head")?,
        records: replay(s)?,
    })
}

/// A Writer with a GC that has not ended. Another Writer comes after it.
struct Old {
    session: Arc<dyn Session>,
    ticket: GcTicket,
}

impl Old {
    fn open(lab: &Lab, world: &Arc<dyn World>) -> Check<Self> {
        let session = writer(lab, world)?;
        let ticket = session.gc_begin().say("gc_begin")?;
        Ok(Old { session, ticket })
    }
}

/// The objects that the epoch `number` puts.
fn objects_of(number: usize) -> Vec<Vec<u8>> {
    objects(number as u64, 2, 500)
}

/// No changing call of the older session may work.
fn fenced(old: &Old, now: &dyn Session, what: &str) -> Check {
    let s = &*old.session;
    if s.epoch() >= now.epoch() {
        return Err(format!("{what}: the epoch did not grow"));
    }
    let before = seen(now)?;
    // The newest version, and objects that are there, do not help.
    let version = before.head.as_ref().map(|(_, v)| v);
    let there = objects_of(1);
    let t = old.ticket;
    let put = |d: &[u8]| s.put(&[d], &mut Vec::new());
    let stream = || s.write_stream(&mut SeededSource::new(1, 100_000)).map(drop);
    let commit = || s.commit(version, &head(NEVER)).map(drop);
    let calls: [(&str, &dyn Fn() -> Result<()>); 8] = [
        ("put", &|| put(b"new")),
        ("a second put", &|| put(&there[0])),
        ("write_stream", &stream),
        ("log_append", &|| s.log_append(b"new").map(drop)),
        ("commit", &commit),
        ("gc_feed", &|| s.gc_feed(t, &ids(&there[..1]))),
        ("gc_finish", &|| s.gc_finish(t, Exec::Auto).map(drop)),
        ("gc_begin", &|| s.gc_begin().map(drop)),
    ];
    for (name, call) in calls {
        match call() {
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("{what}: {name} of an older epoch gave {e}")),
            Ok(()) => return Err(format!("{what}: {name} of an older epoch worked")),
        }
        if seen(now)? != before {
            return Err(format!(
                "{what}: {name} of an older epoch changed the store"
            ));
        }
    }
    Ok(())
}

/// The new epoch can change the store.
fn works(s: &dyn Session, number: usize) -> Check {
    put(s, &objects_of(number))?;
    s.log_append(b"covered").say("log_append")?;
    let version = s.head().say("head")?.map(|(_, v)| v);
    s.commit(version.as_ref(), &head(number)).say("commit")?;
    s.log_append(b"not covered").say("log_append")?;
    s.fsync().say("fsync")
}

fn check(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let first = Old::open(lab, &world)?;
    works(&*first.session, 1)?;
    let second = Old::open(lab, &world)?;
    fenced(&first, &*second.session, "first against second")?;
    works(&*second.session, 2)?;
    let third = Old::open(lab, &world)?;
    fenced(&first, &*third.session, "first against third")?;
    fenced(&second, &*third.session, "second against third")?;
    works(&*third.session, 3)?;
    let s = restart(lab, &world)?;
    for old in [&first, &second, &third] {
        fenced(old, &*s, "after a crash")?;
    }
    works(&*s, 4)
}

/// In a fault world: a crash at each step of an open never brings an epoch
/// back.
fn crash_in_open(lab: &Lab, model: CrashModel) -> Check {
    for n in 0.. {
        let world = lab.new_world(model);
        let Some(f) = world.faults() else {
            return Ok(());
        };
        let s = writer(lab, &world)?;
        works(&*s, 1)?;
        let mut last = s.epoch();
        drop(s);
        let from = f.steps();
        f.crash_at_step(Some(from + n));
        if let Ok(s) = lab.candidate.open(&world, OpenMode::Writer) {
            last = s.epoch();
        }
        let done = f.steps() - from;
        let s = restart(lab, &world)?;
        if s.epoch() <= last {
            return Err(format!("crash at step {n} of an open: an epoch came again"));
        }
        works(&*s, 2)?;
        // The open ended before this step.
        if done < n {
            break;
        }
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome(check(lab, model).and_then(|()| crash_in_open(lab, model)))
}
