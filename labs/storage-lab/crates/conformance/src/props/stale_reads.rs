//! A session that is not the newest writer reads a live object. "Does not
//! exist" is certain, so it must never come for a live object.
//!
//! - `open`: a Reader stops inside its open, at each space call. The writer
//!   runs a GC that moves live objects, commits new ones, and goes on. Then the
//!   Reader goes on.
//! - `reads`: the same with a get of the Reader.
//! - `newer head`: the Reader reads the newest head and then its objects.
//! - `old writer`: an older writer reads after the newer one ran a GC. It gives
//!   the right bytes or CasConflict.

use super::common::{
    Cases, Check, Say, gc, get, head_number, ids, next_head, objects, put, writer,
};
use crate::gate::{Beside, OTHER, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, ErrorKind, Exec, OpenMode, Session, World};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "stale_reads",
    rule: "A Reader, and an older writer, never say that a live object does not exist or is damaged, also beside a GC that moves it and after a newer commit",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 6;
const LEN: usize = 500;
const STOPS: usize = 24;

struct Store {
    world: Arc<dyn World>,
    s: Arc<dyn Session>,
    live: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
    new: Vec<Vec<u8>>,
}

impl Store {
    fn new(lab: &Lab, model: CrashModel) -> Check<Self> {
        let world = lab.new_world(model);
        let s = writer(lab, &View::of(&world).world())?;
        let [live, dead, new] = [1, 2, 3].map(|k| objects(k, N, LEN));
        for (a, b) in live.chunks(1).zip(dead.chunks(1)) {
            put(&*s, a)?;
            put(&*s, b)?;
        }
        next_head(&*s, 1)?;
        Ok(Store {
            world,
            s,
            live,
            dead,
            new,
        })
    }

    /// What the writer does: a GC, a commit of new objects, and a GC again.
    fn work(&self) -> Check {
        work(&*self.s, &self.live, &self.new, 2)
    }
}

fn work(s: &dyn Session, live: &[Vec<u8>], new: &[Vec<u8>], number: usize) -> Check {
    gc(s, &ids(live))?;
    put(s, new)?;
    next_head(s, number)?;
    let mut keep = ids(live);
    keep.extend(ids(new));
    gc(s, &keep)
}

/// The objects must be there. `old`: CasConflict is a right answer too.
fn there(s: &dyn Session, objects: &[Vec<u8>], old: bool, what: &str) -> Check {
    let ids = ids(objects);
    for (i, id) in ids.iter().enumerate() {
        let mut got = None;
        let read = s.get(&[*id], Exec::Auto, &mut |_, d| {
            got = d.map(<[u8]>::to_vec);
            Ok(())
        });
        match read {
            Ok(()) if got.as_ref() == Some(&objects[i]) => {}
            Ok(()) if got.is_none() => {
                return Err(format!("{what}: live object {i} does not exist"));
            }
            Ok(()) => return Err(format!("{what}: live object {i} has wrong bytes")),
            Err(e) if old && e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("{what}: get of live object {i} gave {e}")),
        }
    }
    let mut found = Vec::new();
    match s.exists(&ids, Exec::Auto, &mut found) {
        Ok(()) if found.iter().all(|f| *f) => Ok(()),
        Ok(()) => Err(format!("{what}: exists says false for a live object")),
        Err(e) if old && e.kind == ErrorKind::CasConflict => Ok(()),
        Err(e) => Err(format!("{what}: exists gave {e}")),
    }
}

/// A Reader that stops in its open, or in its reads.
fn reader(lab: &Lab, model: CrashModel, in_open: bool, at: Option<u64>) -> Check<(Beside, usize)> {
    let store = Store::new(lab, model)?;
    let view = View::of(&store.world);
    let world = view.world();
    let open = || {
        let r = lab.candidate.open(&world, OpenMode::Reader);
        r.say("open as Reader")
    };
    let early = match in_open {
        true => None,
        false => Some(open()?),
    };
    let call = || -> Check<Arc<dyn Session>> {
        let s = match &early {
            Some(s) => s.clone(),
            None => open()?,
        };
        if !in_open {
            let got = get(&*s, &ids(&store.live), Exec::Auto)?;
            if got
                .iter()
                .zip(&store.live)
                .any(|(g, w)| g.as_ref() != Some(w))
            {
                return Err("a get gives not all live objects".into());
            }
        }
        Ok(s)
    };
    let Some(at) = at else {
        view.watch(None);
        call()?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (s, worked, how) = beside(&view, at, OTHER, call, || store.work());
    worked?;
    let s = s?;
    let (number, _) = head_number(&*s)?;
    there(&*s, &store.live, false, "the Reader")?;
    if number == 2 {
        there(&*s, &store.new, false, "the Reader, of the newer head")?;
    }
    if number != 2 && how != Beside::NotStopped {
        return Err(format!("the Reader sees the head {number}, not the newest"));
    }
    Ok((how, 0))
}

fn each_stop(lab: &Lab, model: CrashModel, in_open: bool) -> Check<bool> {
    let (_, calls) = reader(lab, model, in_open, None)?;
    let mut stopped = 0;
    for at in stops(calls, STOPS) {
        let (how, _) = reader(lab, model, in_open, Some(at))
            .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
        stopped += usize::from(how != Beside::NotStopped);
    }
    Ok(stopped > 0)
}

/// With no stop: a Reader from before, and the newest head.
fn newer_head(lab: &Lab, model: CrashModel) -> Check<bool> {
    let store = Store::new(lab, model)?;
    let r = lab
        .candidate
        .open(&View::of(&store.world).world(), OpenMode::Reader)
        .say("open as Reader")?;
    there(&*r, &store.live, false, "before")?;
    store.work()?;
    if head_number(&*r)?.0 != 2 {
        return Err("the Reader does not see the newest head".into());
    }
    there(&*r, &store.live, false, "after a GC")?;
    there(&*r, &store.new, false, "of the newer head")?;
    Ok(true)
}

fn old_writer(lab: &Lab, model: CrashModel) -> Check<bool> {
    let store = Store::new(lab, model)?;
    let mut opened = Vec::new();
    for id in ids(&store.live) {
        let r = store.s.open_reader(&id).say("open_reader")?;
        opened.push(r.ok_or("open_reader does not find a live object")?);
    }
    let new = writer(lab, &View::of(&store.world).world())?;
    work(&*new, &store.live, &store.new, 2)?;
    there(&*store.s, &store.live, true, "the old writer")?;
    for (r, want) in opened.iter_mut().zip(&store.live) {
        let mut buf = vec![0; want.len()];
        match r.read_at(0, &mut buf) {
            Ok(()) if buf == *want => {}
            Ok(()) => return Err("an open reader of the old writer gave wrong bytes".into()),
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => return Err(format!("an open reader of the old writer gave {e}")),
        }
    }
    // The dead objects can be there or not.
    let _ = get(&*store.s, &ids(&store.dead), Exec::Auto);
    Ok(true)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    cases.add("open", each_stop(lab, model, true));
    cases.add("reads", each_stop(lab, model, false));
    cases.add("newer head", newer_head(lab, model));
    cases.add("old writer", old_writer(lab, model));
    cases.outcome()
}
