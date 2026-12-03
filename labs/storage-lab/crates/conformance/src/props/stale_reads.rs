//! A session that is not the newest writer reads a live object. "Does not
//! exist" is certain, so it must never come for a live object.
//!
//! - `open`: a Reader stops inside its open, at each space call. The writer
//!   runs a GC that moves live objects, commits new ones, and goes on. Then the
//!   Reader goes on.
//! - `reads`: the same with a get of the Reader.
//! - `newer head`: the Reader reads the head that it sees and then its objects.
//!   It can be the newest one or the one of its open.
//! - `open, reads first`: as `open`, and the Reader reads before it asks for the
//!   head. `in head`: the Reader stops inside `head`, and then it reads the
//!   objects of the head that it got.
//! - `replay`: the Reader stops inside `replay`. New writers open beside it, or
//!   one commits. An Ok has no gap and loses no record that no head covers.
//! - `scan`: the Reader stops inside `scan`. When the writer has ended its work
//!   a new scan gives each live object.
//! - `stream`: a stream runs over a commit of one of its own objects. Then it
//!   ends, and a GC follows. The Reader saw each step.
//! - `old writer`: an older writer reads after the newer one ran a GC. It gives
//!   the right bytes or CasConflict.

use super::common::{
    Cases, Check, Say, data, gc, get, head_number, ids, next_head, objects, put, record, replay,
    scan, writer,
};
use crate::gate::{Beside, OTHER, View, beside, stops};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::stream::LEAF;
use lab_facade::{CrashModel, ErrorKind, Exec, ObjId, OpenMode, Session, Source, World};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

pub(crate) const PROPERTY: Property = Property {
    name: "stale_reads",
    rule: "A Reader, and an older writer, never say that a live object does not exist or is damaged, also beside a GC that moves it and after a newer commit, and a Reader replays no part of the records for all of them",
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
    there(&*r, &store.live, false, "after a GC")?;
    // A Reader can stay at the head of its open.
    if head_number(&*r)?.0 == 2 {
        there(&*r, &store.new, false, "of the newer head")?;
    }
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
    for what in [Stop::OpenReadsFirst, Stop::Head, Stop::Scan] {
        cases.add_some(what.name(), reader_stops(lab, model, what));
    }
    for commits in [false, true] {
        cases.add(
            &format!("replay, commits {commits}"),
            replay_stops(lab, model, commits),
        );
    }
    for at in [false, true] {
        cases.add(
            &format!("stream, ends late {at}"),
            over_stream(lab, model, at),
        );
    }
    cases.outcome()
}

/// Where a Reader stops.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stop {
    OpenReadsFirst,
    Head,
    Scan,
}

impl Stop {
    fn name(self) -> &'static str {
        match self {
            Stop::OpenReadsFirst => "open, reads first",
            Stop::Head => "in head",
            Stop::Scan => "scan",
        }
    }
}

/// A list must have these objects.
fn listed(s: &dyn Session, objects: &[Vec<u8>], what: &str) -> Check {
    let all = scan(s, 4)?;
    match ids(objects).iter().position(|id| !all.contains(id)) {
        None => Ok(()),
        Some(i) => Err(format!("{what}: scan does not give live object {i}")),
    }
}

/// Gives the calls when `at` is `None`.
fn reader_stop(
    lab: &Lab,
    model: CrashModel,
    what: Stop,
    at: Option<u64>,
) -> Check<(Beside, usize)> {
    let store = Store::new(lab, model)?;
    let view = View::of(&store.world);
    let world = view.world();
    let open = || {
        let r = lab.candidate.open(&world, OpenMode::Reader);
        r.say("open as Reader")
    };
    let early = match what {
        Stop::OpenReadsFirst => None,
        _ => Some(open()?),
    };
    if what == Stop::Head {
        // The head that the Reader asks for is new to it. A GC can move the
        // objects of it.
        for (a, b) in store.new.chunks(1).zip(objects(4, N, LEN).chunks(1)) {
            put(&*store.s, a)?;
            put(&*store.s, b)?;
        }
        next_head(&*store.s, 2)?;
    }
    let work = || -> Check {
        if what != Stop::Head {
            return store.work();
        }
        let mut keep = ids(&store.live);
        keep.extend(ids(&store.new));
        gc(&*store.s, &keep)?;
        gc(&*store.s, &keep)
    };
    let call = || -> Check<(Arc<dyn Session>, usize)> {
        let s = match &early {
            Some(s) => s.clone(),
            None => open()?,
        };
        let number = match what {
            Stop::OpenReadsFirst => 1,
            Stop::Head => head_number(&*s)?.0,
            Stop::Scan => {
                // Changes run beside it, so the list itself has no rule. But
                // nothing is damaged or gone.
                match s.scan(None, 100) {
                    Ok(_) => {}
                    Err(e) if e.kind == ErrorKind::Transient => {}
                    Err(e) => return Err(format!("scan beside a GC gave {e}")),
                }
                1
            }
        };
        Ok((s, number))
    };
    let Some(at) = at else {
        view.watch(None);
        call()?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (got, worked, how) = beside(&view, at, OTHER, call, work);
    worked?;
    let (s, number) = got?;
    // With no call of `head` in between. The objects of the newer head come
    // first: a design can read all again when it misses an older one.
    if number == 2 {
        there(&*s, &store.new, false, "the Reader, of the newer head")?;
    }
    there(&*s, &store.live, false, "the Reader")?;
    if what == Stop::Scan {
        head_number(&*s)?;
        listed(&*s, &store.live, "after the GC")?;
    }
    Ok((how, 0))
}

/// `None`: the list is in memory, so a scan makes no call to stop at.
fn reader_stops(lab: &Lab, model: CrashModel, what: Stop) -> Check<Option<bool>> {
    let (_, calls) = reader_stop(lab, model, what, None)?;
    if what == Stop::Scan && calls == 0 {
        reader_stop(lab, model, what, Some(0))?;
        return Ok(None);
    }
    let mut stopped = 0;
    for at in stops(calls, STOPS) {
        let (how, _) = reader_stop(lab, model, what, Some(at))
            .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
        stopped += usize::from(how != Beside::NotStopped);
    }
    Ok(Some(stopped > 0))
}

const RECORDS: usize = 4;

fn replay_stop(
    lab: &Lab,
    model: CrashModel,
    commits: bool,
    at: Option<u64>,
) -> Check<(Beside, usize)> {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    next_head(&*s, 1)?;
    for n in 0..RECORDS {
        s.log_append(&record(n)).say("log_append")?;
    }
    s.fsync().say("fsync")?;
    let view = View::of(&world);
    let r = lab
        .candidate
        .open(&view.world(), OpenMode::Reader)
        .say("open as Reader")?;
    let call = || -> Check<Option<Vec<Vec<u8>>>> {
        let mut out = Vec::new();
        let got = r.replay(&mut |_, rec| {
            out.push(rec.to_vec());
            Ok(())
        });
        match got {
            Ok(()) => Ok(Some(out)),
            // It may ask for a new try, but nothing is damaged or gone.
            Err(e) if e.kind == ErrorKind::Transient => Ok(None),
            Err(e) => Err(format!("replay gave {e}")),
        }
    };
    let Some(at) = at else {
        view.watch(None);
        call()?;
        return Ok((Beside::NotStopped, view.calls().len()));
    };
    let (got, work, how) = beside(&view, at, OTHER, call, || -> Check {
        for n in 0..2 {
            let s = writer(lab, &world)?;
            let all = replay(&*s)?;
            if all.len() != RECORDS + n && !commits {
                return Err("the new writer does not replay all records".into());
            }
            if commits && n == 0 {
                next_head(&*s, 2)?;
            }
            s.log_append(&record(RECORDS + n)).say("log_append")?;
            s.fsync().say("fsync")?;
        }
        Ok(())
    });
    work?;
    let Some(got) = got? else {
        return Ok((how, 0));
    };
    let all: Vec<Vec<u8>> = (0..RECORDS + 2).map(record).collect();
    let later = &all[RECORDS..];
    // All from before, and then a part of the later ones. After a commit there
    // can be only later ones.
    let right = match got.strip_prefix(&all[..RECORDS]) {
        Some(rest) => later.starts_with(rest),
        None => commits && later.starts_with(&got),
    };
    if !right {
        return Err(format!(
            "replay gave Ok with {} records, {RECORDS} were synced",
            got.len()
        ));
    }
    Ok((how, 0))
}

fn replay_stops(lab: &Lab, model: CrashModel, commits: bool) -> Check<bool> {
    let (_, calls) = replay_stop(lab, model, commits, None)?;
    let mut stopped = 0;
    for at in stops(calls, STOPS) {
        let (how, _) = replay_stop(lab, model, commits, Some(at))
            .map_err(|e| format!("stopped at call {at} of {calls}: {e}"))?;
        stopped += usize::from(how != Beside::NotStopped);
    }
    Ok(stopped > 0)
}

/// A stream that waits in its middle.
struct Slow {
    data: Vec<u8>,
    half: Sender<()>,
    go: Receiver<()>,
    waited: bool,
}

impl Source for Slow {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> lab_facade::Result<()> {
        if off > 0 && !self.waited {
            self.waited = true;
            let _ = self.half.send(());
            // A test always ends.
            let _ = self.go.recv_timeout(Duration::from_secs(3));
        }
        let at = off as usize;
        buf.copy_from_slice(&self.data[at..at + buf.len()]);
        Ok(())
    }
}

/// `late`: the Reader opens after the stream, else in the middle of it.
fn over_stream(lab: &Lab, model: CrashModel, late: bool) -> Check<bool> {
    // More than one read of a source, and not the same bytes again.
    let bytes = data(77, 3 << 20);
    // The first leaf of the layout of the facade. A design with another layout
    // has no object twice, and the rule holds all the same.
    let x = vec![bytes[..LEAF].to_vec()];
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let (half, at_half) = channel();
    let (go, gone) = channel();
    let mut source = Slow {
        data: bytes,
        half,
        go: gone,
        waited: false,
    };
    std::thread::scope(|sc| -> Check {
        let stream = sc.spawn(|| s.write_stream(&mut source));
        let in_half = at_half.recv_timeout(Duration::from_secs(3)).is_ok();
        // A design can make the put or the commit wait for the stream.
        let work = sc.spawn(|| put(&*s, &x).and_then(|()| next_head(&*s, 1).map(drop)));
        let start = std::time::Instant::now();
        while in_half && !work.is_finished() && start.elapsed() < crate::gate::SAME {
            std::thread::sleep(Duration::from_millis(1));
        }
        if late {
            let _ = go.send(());
        }
        // The Reader of `late` opens when the stream can have ended.
        let early = match late || !work.is_finished() {
            true => None,
            false => Some(lab.candidate.open(&world, OpenMode::Reader)),
        };
        let _ = go.send(());
        let wrote = stream.join().expect("the stream ends");
        wrote.say("write_stream")?;
        work.join().expect("the commit ends")?;
        let r = match early {
            Some(r) => r,
            None => lab.candidate.open(&world, OpenMode::Reader),
        };
        let r = r.say("open as Reader")?;
        there(&*r, &x, false, "before")?;
        next_head(&*s, 2)?;
        head_number(&*r)?;
        there(&*r, &x, false, "after the stream")?;
        let live: Vec<ObjId> = ids(&x);
        gc(&*s, &live)?;
        there(&*r, &x, false, "after a GC")?;
        next_head(&*s, 3)?;
        gc(&*s, &live)?;
        head_number(&*r)?;
        there(&*r, &x, false, "after two GCs")?;
        let new = lab.candidate.open(&world, OpenMode::Reader);
        there(&*new.say("open as Reader")?, &x, false, "a new Reader")
    })?;
    Ok(true)
}
