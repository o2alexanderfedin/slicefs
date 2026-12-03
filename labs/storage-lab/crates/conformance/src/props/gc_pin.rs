//! An object put, put again or read after gc_begin survives; dead objects go;
//! a crash at any step of a GC loses no live object.
//!
//! Real storage has no crash inside a GC, only after it.

use super::common::{
    Check, Say, Script, all_go, all_there, feed, gc, head, head_number, ids, next_head, objects,
    outcome, put, scan, slices, sorted, writer, wrong,
};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, Exec, ObjId, ObjReader, Result, SeededSource, Session, Source, StreamRef, World,
    get_all, put_all,
};
use std::ops::Range;
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "gc_pin",
    rule: "An object put, put again or read after gc_begin survives; dead objects go; a crash at any step of a GC loses no live object",
    backends: &[Backend::FaultWorld, Backend::LocalFs, Backend::S3],
    models: BOTH,
    run,
};

/// The objects of each kind.
const N: usize = 12;
const LEN: usize = 900;
/// The seed and the length of the stream.
const STREAM: u64 = 9;
const STREAM_LEN: u64 = 200_000;

/// Objects that are not in the live set and that the caller uses after
/// `gc_begin`.
struct Used {
    again: Vec<Vec<u8>>,
    got: Vec<Vec<u8>>,
    opened: Vec<Vec<u8>>,
    read: Vec<Vec<u8>>,
    new: Vec<Vec<u8>>,
}

impl Used {
    /// Uses the objects `at`. `readers` are open since before `gc_begin`.
    fn touch(
        &self,
        s: &dyn Session,
        readers: &mut [Box<dyn ObjReader>],
        at: Range<usize>,
    ) -> Check {
        put(s, &self.again[at.clone()])?;
        put(s, &self.new[at.clone()])?;
        let mut found = 0;
        let wanted = ids(&self.got[at.clone()]);
        get_all(s, &wanted, Exec::Auto, &mut |_, d| {
            found += usize::from(d.is_some());
            Ok(())
        })
        .say("get")?;
        for id in ids(&self.opened[at.clone()]) {
            found += usize::from(s.open_reader(&id).say("open_reader")?.is_some());
        }
        for r in &mut readers[at.clone()] {
            r.read_at(0, &mut [0; 10]).say("read_at")?;
        }
        if found != 2 * at.len() {
            return Err("an object went before gc_finish".into());
        }
        Ok(())
    }

    fn all_there(&self, s: &dyn Session) -> Check {
        all_there(s, &self.again, "put again after gc_begin")?;
        all_there(s, &self.got, "got after gc_begin")?;
        all_there(s, &self.opened, "opened after gc_begin")?;
        all_there(s, &self.read, "read by an open reader after gc_begin")?;
        all_there(s, &self.new, "put after gc_begin")
    }
}

fn stream(s: &dyn Session) -> Check<StreamRef> {
    s.write_stream(&mut SeededSource::new(STREAM, STREAM_LEN))
        .say("write_stream")
}

fn stream_there(s: &dyn Session, r: &StreamRef, what: &str) -> Check {
    let mut want = vec![0; STREAM_LEN as usize];
    SeededSource::new(STREAM, STREAM_LEN)
        .read_at(0, &mut want)
        .say("source")?;
    let mut got = vec![0; want.len()];
    let n = s
        .read_stream(r, 0, &mut got)
        .say(&format!("{what}: read_stream"))?;
    if n != want.len() || got != want {
        return Err(format!("{what}: the stream has wrong bytes"));
    }
    Ok(())
}

/// The pins, with no crash.
fn pins(lab: &Lab, model: CrashModel) -> Check {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let live = objects(6, N, LEN);
    let dead = objects(7, N, LEN);
    let used = Used {
        again: objects(1, N, LEN),
        got: objects(2, N, LEN),
        opened: objects(3, N, LEN),
        read: objects(4, N, LEN),
        new: objects(5, N, LEN),
    };
    for set in [&live, &dead, &used.again, &used.got] {
        put(&*s, set)?;
    }
    put(&*s, &used.opened)?;
    put(&*s, &used.read)?;
    s.commit(None, &head(1)).say("commit")?;
    let mut readers = Vec::new();
    for id in ids(&used.read) {
        let r = s.open_reader(&id).say("open_reader")?;
        readers.push(r.ok_or("open_reader does not find an object")?);
    }

    // One half is used before the live set is fed, the other half after it.
    let t = s.gc_begin().say("gc_begin")?;
    used.touch(&*s, &mut readers, 0..N / 2)?;
    feed(&*s, t, &ids(&live)).say("gc_feed")?;
    used.touch(&*s, &mut readers, N / 2..N)?;
    let new_stream = stream(&*s)?;
    s.gc_finish(t, Exec::Auto).say("gc_finish")?;
    all_there(&*s, &live, "live")?;
    used.all_there(&*s)?;
    stream_there(&*s, &new_stream, "a stream written after gc_begin")?;
    all_go(&*s, &ids(&live), &dead, "dead")?;
    // The pin of a put holds until a commit. The pin of a read ends with its
    // GC.
    drop(readers);
    gc(&*s, &ids(&live))?;
    all_there(&*s, &used.again, "put again, no commit yet")?;
    all_there(&*s, &used.new, "put, no commit yet")?;
    stream_there(&*s, &new_stream, "a stream, no commit yet")?;
    for (set, what) in [(&used.got, "got"), (&used.opened, "opened")] {
        all_go(&*s, &ids(&live), set, &format!("{what} before this GC"))?;
    }
    next_head(&*s, 2)?;
    gc(&*s, &ids(&live))?;
    for set in [&used.again, &used.new, &used.read] {
        all_go(&*s, &ids(&live), set, "used before the commit")?;
    }
    if sorted(scan(&*s, 100)?) != sorted(ids(&live)) {
        return Err("the next GC did not leave exactly the live set".into());
    }

    // A stream lives by the ids that the session gives for it.
    let old_stream = stream(&*s)?;
    next_head(&*s, 3)?;
    let mut keep = ids(&live);
    s.stream_objects(&old_stream, &mut |id| {
        keep.push(*id);
        Ok(())
    })
    .say("stream_objects")?;
    gc(&*s, &keep)?;
    stream_there(&*s, &old_stream, "a stream of the live set")?;
    all_there(&*s, &live, "live")
}

/// The calls of the crash script.
const CALLS: usize = 9;

#[derive(Default)]
struct Done {
    /// A barrier with Ok came after the objects that were put after
    /// `gc_begin`.
    kept: bool,
}

/// The objects of the crash script.
struct Sets {
    live: Vec<Vec<u8>>,
    dead: Vec<Vec<u8>>,
    /// Not in the live set, but put again after `gc_begin`.
    again: Vec<Vec<u8>>,
    /// First put after `gc_begin`.
    new: Vec<Vec<u8>>,
}

fn script(s: &dyn Session, calls: usize, sets: &Sets, done: &mut Done) -> Result<()> {
    let mut out = Vec::new();
    let mut put = |set: &[Vec<u8>]| put_all(s, &slices(set), &mut out);
    let mut ticket = None;
    for call in 0..calls {
        match (call, ticket) {
            (0, _) => put(&sets.live)?,
            (1, _) => put(&sets.dead)?,
            (2, _) => put(&sets.again)?,
            (3, _) => drop(s.commit(None, &head(1))?),
            (4, _) => ticket = Some(s.gc_begin()?),
            (5, _) => {
                put(&sets.again)?;
                put(&sets.new)?;
            }
            (6, _) => {
                s.barrier()?;
                done.kept = true;
            }
            (7, Some(t)) => feed(s, t, &ids(&sets.live))?,
            (8, Some(t)) => drop(s.gc_finish(t, Exec::Auto)?),
            _ => return wrong("script", "no such call"),
        }
    }
    Ok(())
}

fn check(lab: &Lab, world: &Arc<dyn World>, sets: &Sets, done: &Done) -> Check {
    let s = writer(lab, world)?;
    let (number, _) = head_number(&*s)?;
    let mut keep: Vec<ObjId> = Vec::new();
    if number == 1 {
        all_there(&*s, &sets.live, "live after the crash")?;
        keep.extend(ids(&sets.live));
    } else if done.kept {
        return Err("the head is lost".into());
    }
    if done.kept {
        all_there(&*s, &sets.again, "put again before the crash")?;
        all_there(&*s, &sets.new, "new before the crash")?;
        keep.extend(ids(&sets.again));
        keep.extend(ids(&sets.new));
    }
    // A GC that a crash stopped does no harm to the next one.
    gc(&*s, &keep)?;
    all_go(&*s, &keep, &sets.dead, "dead after the next GC")?;
    if sorted(scan(&*s, 100)?) != sorted(keep) {
        return Err("the GC after the crash did not leave exactly its live set".into());
    }
    if number == 1 {
        all_there(&*s, &sets.live, "live after the next GC")?;
    }
    Ok(())
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let sets = Sets {
        live: objects(6, N, LEN),
        dead: objects(7, N, LEN),
        again: objects(8, N, LEN),
        new: objects(9, N, LEN),
    };
    let script = Script {
        calls: CALLS,
        between: false,
        run: &|s, calls, done| script(s, calls, &sets, done),
        check: &|world, done| check(lab, world, &sets, done),
    };
    outcome(pins(lab, model).and_then(|()| script.crash_everywhere(lab, model)))
}
