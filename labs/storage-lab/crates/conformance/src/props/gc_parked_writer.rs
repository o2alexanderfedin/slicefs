//! A writer that is parked between a dedup hit and the head change loses no
//! object to a GC that runs beside it (gate G3).
//!
//! The writer puts objects that are there already and that no live set has.
//! Then it publishes a head that needs them. It stops in one of two ways:
//!
//! - Between its calls, on a channel. Every backend can do this.
//! - Inside a call, at each space call that the put or the commit makes. Only
//!   a world with holds can do this. The GC can be parked at the same space
//!   call, so the hold ends when the GC is done, is parked too, or waits for
//!   the writer. There is no sleep.
//!
//! The case "the put runs at `gc_begin`" counts only when `gc_begin` returned
//! while the writer was parked. When `gc_begin` waits and the put ends first,
//! the put came before the GC, and the live set is the job of the caller.

use super::common::{
    Check, Say, all_gone, all_there, feed, head, head_number, ids, objects, outcome_or_not_run,
    put, restart, writer,
};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{CrashModel, Exec, Faults, ObjId, Session, Space, Version, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

pub(crate) const PROPERTY: Property = Property {
    name: "gc_parked_writer",
    rule: "A writer that is parked between a dedup hit and the head change loses no object to a GC that runs beside it (gate G3)",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 8;
const LEN: usize = 500;
/// A GC that can wait for the writer has this long before the writer goes on.
const WAIT: Duration = Duration::from_millis(100);

/// Where the writer is when the GC starts.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Order {
    /// The GC starts while the writer is parked in its put.
    PutThenBegin,
    /// The GC starts, then the writer parks in its put.
    BeginThenPut,
    /// The GC starts, the put returns, then the writer parks in its commit.
    BeginThenCommit,
}

/// A store with live objects, with objects that the writer will hit, and with
/// dead objects.
struct Store {
    world: Arc<dyn World>,
    s: Arc<dyn Session>,
    version: Version,
    live: Vec<Vec<u8>>,
    hit: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
}

impl Store {
    fn new(lab: &Lab, model: CrashModel) -> Check<Self> {
        let world = lab.new_world(model);
        let s = writer(lab, &world)?;
        let [live, hit, dead] = [1, 2, 3].map(|k| objects(k, N, LEN));
        for set in [&live, &hit, &dead] {
            put(&*s, set)?;
        }
        let version = s.commit(None, &head(1)).say("commit")?;
        Ok(Store {
            world,
            s,
            version,
            live,
            hit,
            dead,
        })
    }

    fn commit(&self) -> Check {
        self.s
            .commit(Some(&self.version), &head(2))
            .say("commit of the writer")?;
        Ok(())
    }

    fn sweep(&self, t: lab_facade::GcTicket, live: &[ObjId]) -> Check {
        feed(&*self.s, t, live).say("gc_feed")?;
        self.s.gc_finish(t, Exec::Auto).say("gc_finish")?;
        Ok(())
    }

    /// After both are done: the head is there with its objects, also after a
    /// crash.
    fn check(self, lab: &Lab, with_live: bool) -> Check {
        let Store {
            world,
            s,
            live,
            hit,
            dead,
            ..
        } = self;
        let there = |s: &dyn Session, what: &str| {
            if head_number(s)?.0 != 2 {
                return Err(format!("{what}: the head is not the one of the writer"));
            }
            all_there(s, &hit, what)?;
            if with_live {
                all_there(s, &live, &format!("{what} (live)"))?;
            }
            Ok(())
        };
        there(&*s, "object of the parked writer")?;
        all_gone(&*s, &dead, "dead")?;
        drop(s);
        there(
            &*restart(lab, &world)?,
            "object of the writer, after a crash",
        )
    }
}

/// The writer stops between its calls.
fn between_calls(lab: &Lab, model: CrashModel) -> Check {
    let store = Store::new(lab, model)?;
    let (to_writer, from_gc) = mpsc::channel::<()>();
    let (to_gc, from_writer) = mpsc::channel::<()>();
    let t = store.s.gc_begin().say("gc_begin")?;
    let store_ref = &store;
    std::thread::scope(|sc| {
        let w = sc.spawn(move || {
            let store = store_ref;
            let hit = put(&*store.s, &store.hit);
            // A closed channel means that the other side failed.
            let _ = to_gc.send(());
            let _ = from_gc.recv();
            hit.and_then(|()| store.commit())
        });
        let _ = from_writer.recv();
        let swept = store.sweep(t, &ids(&store.live));
        let _ = to_writer.send(());
        w.join().expect("the writer ends").and(swept)
    })?;
    store.check(lab, true)
}

/// The space calls of a put of objects that are there, and of a commit.
fn calls(lab: &Lab, model: CrashModel) -> Check<[Vec<(Space, &'static str)>; 2]> {
    let store = Store::new(lab, model)?;
    let seen = || {
        store
            .world
            .faults()
            .map(Faults::ops_seen)
            .unwrap_or_default()
    };
    let new = |before: Vec<(Space, &'static str, u64)>| {
        seen()
            .into_iter()
            .filter(|c| !before.contains(c))
            .map(|(space, op, _)| (space, op))
            .collect::<Vec<_>>()
    };
    let before = seen();
    put(&*store.s, &store.hit)?;
    let of_put = new(before);
    let before = seen();
    store.commit()?;
    Ok([of_put, new(before)])
}

/// The writer stops inside a call. Gives true when it was parked.
fn inside_a_call(
    lab: &Lab,
    model: CrashModel,
    (space, op): (Space, &'static str),
    order: Order,
    with_live: bool,
) -> Check<bool> {
    let store = Store::new(lab, model)?;
    let Some(f) = store.world.faults() else {
        return Ok(false);
    };
    let live = if with_live {
        ids(&store.live)
    } else {
        Vec::new()
    };
    let begin = || store.s.gc_begin().say("gc_begin");
    let early = match order {
        Order::PutThenBegin => None,
        Order::BeginThenPut | Order::BeginThenCommit => Some(begin()?),
    };
    if order == Order::BeginThenCommit {
        put(&*store.s, &store.hit)?;
    }
    f.hold(space, op, true).say("hold")?;
    let begun = AtomicBool::new(false);
    let (parked, beside) = std::thread::scope(|sc| {
        let w = sc.spawn(|| {
            if order != Order::BeginThenCommit {
                put(&*store.s, &store.hit)?;
            }
            store.commit()
        });
        while f.parked(space, op) == 0 && !w.is_finished() {
            std::thread::yield_now();
        }
        let parked = f.parked(space, op) > 0;
        let (done, gc_done) = mpsc::channel();
        let (store, live, begin, begun) = (&store, &live, &begin, &begun);
        let g = sc.spawn(move || {
            let t = match early {
                Some(t) => Ok(t),
                None => begin(),
            };
            begun.store(true, Ordering::SeqCst);
            let swept = t.and_then(|t| store.sweep(t, live));
            // A closed channel means that nobody waits.
            let _ = done.send(());
            swept
        });
        // The GC is done, or it is parked too, or it waits for the writer.
        let start = std::time::Instant::now();
        while f.parked(space, op) < 2 && start.elapsed() < WAIT {
            match gc_done.recv_timeout(Duration::from_millis(1)) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
        let beside = parked && begun.load(Ordering::SeqCst);
        let released = f.hold(space, op, false).say("hold");
        let written = w.join().expect("the writer ends");
        let swept = g.join().expect("the GC ends");
        released.and(written).and(swept).map(|()| (parked, beside))
    })?;
    if order == Order::PutThenBegin && !beside {
        return Ok(false);
    }
    store.check(lab, with_live)?;
    Ok(parked)
}

fn check(lab: &Lab, model: CrashModel) -> Check<Option<String>> {
    between_calls(lab, model).map_err(|e| format!("parked between the calls: {e}"))?;
    if lab.new_world(model).faults().is_none() {
        return Ok(None);
    }
    let [of_put, of_commit] = calls(lab, model)?;
    let mut counts = [0; 2];
    for (order, of, count) in [
        (Order::BeginThenPut, &of_put, 0),
        (Order::BeginThenCommit, &of_commit, 1),
        (Order::PutThenBegin, &of_put, 0),
    ] {
        for call in of {
            for with_live in [true, false] {
                let parked = inside_a_call(lab, model, *call, order, with_live)
                    .map_err(|e| format!("{order:?}, parked at {:?} {}: {e}", call.0, call.1))?;
                counts[count] += usize::from(parked);
            }
        }
    }
    if counts.contains(&0) {
        return Ok(Some(
            "no call of a put or of a commit can park the writer".into(),
        ));
    }
    Ok(None)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    outcome_or_not_run(check(lab, model))
}
