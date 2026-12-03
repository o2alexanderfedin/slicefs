//! A writer that is parked between a dedup hit and the head change loses no
//! object to a GC that runs beside it (gate G3, S3-04).
//!
//! The writer puts objects that are there already and that no live set has,
//! and writes a new stream. Then it publishes a head that needs them. The GC
//! comes in each of these orders:
//!
//! - `HitThenGc`: the put has returned, then the whole GC runs, then the writer
//!   commits. This is the order of S3-04.
//! - `BeginHitThenFinish`: the GC starts, the put returns, the GC ends, then
//!   the writer commits.
//! - `BeginThenWrite`: the GC starts. Then the writer stops inside its put, its
//!   stream or its commit, at each space call, and the GC ends beside it.
//! - `WriteThenGc`: the writer stops inside its put, its stream or its commit,
//!   at each space call, and the whole GC runs beside it.
//!
//! A writer that stopped before its commit also waits with the commit until
//! the GC has ended. So a GC that waits for a put cannot say that the commit
//! came first. The objects are checked in each run, also when the GC waited
//! for the writer. An order in which the writer never stopped is a NotRun.

use super::common::{
    Cases, Check, Say, all_go, all_there, feed, head, head_number, ids, objects, put, restart,
    writer,
};
use crate::gate::{Beside, SAME, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, Exec, GcTicket, ObjId, SeededSource, Session, Source, StreamRef, Version, World,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(crate) const PROPERTY: Property = Property {
    name: "gc_parked_writer",
    rule: "A writer that is parked between a dedup hit and the head change, or in a put, a stream or a commit, loses no object to a GC that runs beside it or starts after the hit (gate G3, S3-04)",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

const N: usize = 8;
const LEN: usize = 500;
/// The seed and the length of the stream.
const STREAM: u64 = 21;
const STREAM_LEN: u64 = 100_000;
/// The most stops of one order of a put, and of a stream.
const STOPS: [usize; 2] = [40, 12];
/// The writer waits at most this long for the end of the GC.
const LATE: Duration = Duration::from_secs(3);

/// What the writer does before its commit.
#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
    /// It puts objects that are there.
    Put,
    /// It writes a stream that is new.
    Stream,
    /// It writes a stream that is there, and that no live set has.
    StreamAgain,
}

/// When the GC comes.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Order {
    HitThenGc,
    BeginHitThenFinish,
    BeginThenWrite,
    WriteThenGc,
}

/// A store with live objects, with objects that the writer will hit, and with
/// dead objects.
struct Store {
    world: Arc<dyn World>,
    view: Arc<View>,
    s: Arc<dyn Session>,
    version: Version,
    live: Vec<Vec<u8>>,
    hit: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
    what: What,
}

impl Store {
    fn new(lab: &Lab, model: CrashModel, what: What) -> Check<Self> {
        let world = lab.new_world(model);
        let view = View::of(&world);
        let s = writer(lab, &view.world())?;
        let [live, hit, dead] = [1, 2, 3].map(|k| objects(k, N, LEN));
        for set in [&live, &hit, &dead] {
            put(&*s, set)?;
        }
        if what == What::StreamAgain {
            s.write_stream(&mut SeededSource::new(STREAM, STREAM_LEN))
                .say("write_stream")?;
        }
        let version = s.commit(None, &head(1)).say("commit")?;
        Ok(Store {
            world,
            view,
            s,
            version,
            live,
            hit,
            dead,
            what,
        })
    }

    /// The call of the writer before its commit.
    fn write(&self) -> Check<Option<StreamRef>> {
        if self.what == What::Put {
            return put(&*self.s, &self.hit).map(|()| None);
        }
        self.stream(&self.s).map(Some)
    }

    fn commit(&self) -> Check {
        self.s
            .commit(Some(&self.version), &head(2))
            .say("commit of the writer")?;
        Ok(())
    }

    fn begin(&self) -> Check<GcTicket> {
        self.s.gc_begin().say("gc_begin")
    }

    /// The GC after `gc_begin`. When the head of the writer was published
    /// before `gc_begin` returned, the live set has its objects.
    fn sweep(&self, t: GcTicket, live: &[ObjId]) -> Check {
        let mut live = live.to_vec();
        if head_number(&*self.s)?.0 == 2 {
            self.keep(&self.s, &mut live)?;
        }
        feed(&*self.s, t, &live).say("gc_feed")?;
        self.s.gc_finish(t, Exec::Auto).say("gc_finish")?;
        Ok(())
    }

    /// Adds the objects that the head of the writer needs.
    fn keep(&self, s: &Arc<dyn Session>, live: &mut Vec<ObjId>) -> Check {
        if self.what == What::Put {
            live.extend(ids(&self.hit));
            return Ok(());
        }
        // The same stream has the same name, so this writes nothing new.
        let r = self.stream(s)?;
        s.stream_objects(&r, &mut |id| {
            live.push(*id);
            Ok(())
        })
        .say("stream_objects")
    }

    fn stream(&self, s: &Arc<dyn Session>) -> Check<StreamRef> {
        s.write_stream(&mut SeededSource::new(STREAM, STREAM_LEN))
            .say("write_stream")
    }

    /// After both are done: the head is there with its objects, also after a
    /// crash, and the dead objects go.
    fn check(self, lab: &Lab, with_live: bool, stream: Option<StreamRef>) -> Check {
        let there = |s: &dyn Session, what: &str| {
            if head_number(s)?.0 != 2 {
                return Err(format!("{what}: the head is not the one of the writer"));
            }
            match &stream {
                None => all_there(s, &self.hit, what)?,
                Some(r) => stream_there(s, r, what)?,
            }
            if with_live {
                all_there(s, &self.live, &format!("{what} (live)"))?;
            }
            Ok(())
        };
        there(&*self.s, "object of the parked writer")?;
        let Store { world, s, view, .. } = self;
        drop((s, view));
        let s = restart(lab, &world)?;
        there(&*s, "object of the writer, after a crash")?;
        let mut keep = match with_live {
            true => ids(&self.live),
            false => Vec::new(),
        };
        match &stream {
            None => keep.extend(ids(&self.hit)),
            Some(r) => {
                s.stream_objects(r, &mut |id| {
                    keep.push(*id);
                    Ok(())
                })
                .say("stream_objects")?;
            }
        }
        super::common::gc(&*s, &keep)?;
        all_go(&*s, &keep, &self.dead, "dead")?;
        there(&*s, "object of the writer, after the next GC")
    }
}

fn stream_there(s: &dyn Session, r: &StreamRef, what: &str) -> Check {
    let mut want = vec![0; STREAM_LEN as usize];
    SeededSource::new(STREAM, STREAM_LEN)
        .read_at(0, &mut want)
        .say("source")?;
    let mut got = vec![0; want.len()];
    let n = s
        .read_stream(r, 0, &mut got)
        .say(&format!("{what}: missing, read_stream"))?;
    if n != want.len() || got != want {
        return Err(format!("{what}: the stream has wrong bytes"));
    }
    Ok(())
}

/// One run. Gives how the GC ran beside the writer.
fn one(
    lab: &Lab,
    model: CrashModel,
    what: What,
    order: Order,
    at: u64,
    with_live: bool,
) -> Check<Beside> {
    let store = Store::new(lab, model, what)?;
    let live = match with_live {
        true => ids(&store.live),
        false => Vec::new(),
    };
    let (stream, how) = match order {
        Order::HitThenGc | Order::BeginHitThenFinish => {
            let early = match order {
                Order::HitThenGc => None,
                _ => Some(store.begin()?),
            };
            let stream = store.write()?;
            let t = match early {
                Some(t) => t,
                None => store.begin()?,
            };
            store.sweep(t, &live)?;
            store.commit()?;
            (stream, Beside::Whole)
        }
        Order::BeginThenWrite | Order::WriteThenGc => {
            let early = match order {
                Order::BeginThenWrite => Some(store.begin()?),
                _ => None,
            };
            let ended = AtomicBool::new(false);
            let (written, swept, how) = beside(
                &store.view,
                at,
                SAME,
                || {
                    let stream = store.write()?;
                    let start = Instant::now();
                    let stopped = store.view.calls().len() as u64 > at;
                    while stopped && !ended.load(Ordering::SeqCst) && start.elapsed() < LATE {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                    store.commit().map(|()| stream)
                },
                || {
                    let swept = match early {
                        Some(t) => store.sweep(t, &live),
                        None => store.begin().and_then(|t| store.sweep(t, &live)),
                    };
                    ended.store(true, Ordering::SeqCst);
                    swept
                },
            );
            swept?;
            (written?, how)
        }
    };
    store.check(lab, with_live, stream)?;
    Ok(how)
}

/// The space calls of the writer.
fn count(lab: &Lab, model: CrashModel, what: What) -> Check<usize> {
    let store = Store::new(lab, model, what)?;
    store.view.watch(None);
    store.write()?;
    store.commit()?;
    Ok(store.view.calls().len())
}

/// Each stop of one order. Gives true when the order came.
fn each_stop(lab: &Lab, model: CrashModel, what: What, order: Order) -> Check<bool> {
    let calls = count(lab, model, what)?;
    let mut stopped = 0;
    let (most, lives) = match what {
        What::Put => (STOPS[0], &[true, false][..]),
        _ => (STOPS[1], &[true][..]),
    };
    for at in stops(calls, most) {
        for with_live in lives.iter().copied() {
            let how = one(lab, model, what, order, at, with_live)
                .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
            stopped += usize::from(how != Beside::NotStopped);
        }
    }
    Ok(stopped > 0)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    for what in [What::Put, What::Stream, What::StreamAgain] {
        for order in [Order::HitThenGc, Order::BeginHitThenFinish] {
            for with_live in [true, false] {
                let r = one(lab, model, what, order, 0, with_live).map(|_| true);
                cases.add(&format!("{order:?} {what:?}, live {with_live}"), r);
            }
        }
        for order in [Order::BeginThenWrite, Order::WriteThenGc] {
            let r = each_stop(lab, model, what, order);
            cases.add(&format!("{order:?} {what:?}"), r);
        }
    }
    cases.outcome()
}
