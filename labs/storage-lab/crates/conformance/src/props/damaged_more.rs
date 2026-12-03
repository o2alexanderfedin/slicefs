//! More cases of `damaged_store`. The top of that file says what they are.

use super::common::{
    Cases, Check, Say, all_there, feed, gc, head, ids, next_head, objects, put, record, replay,
    weakness, writer,
};
use super::damaged_store::{Harm, LEN, N, PROPERTY, harm, look};
use super::workload::faults;
use crate::Lab;
use crate::gate::{Beside, SAME, View, beside, stops};
use lab_facade::{
    CrashModel, ErrorKind, Exec, Fault, FaultRule, ObjId, OpenMode, SeededSource, Session, Space,
    World,
};
use std::sync::Arc;

pub(crate) fn add(lab: &Lab, model: CrashModel, cases: &mut Cases) {
    for how in LEFT {
        let r = after(lab, model, how);
        // Not every design makes a call that can fail in a stream.
        if how != Left::AfterStreamError || r != Ok(false) {
            cases.add(&format!("after {how:?}"), r);
        }
    }
    cases.add("then a GC, same host", then_gcs(lab, model, false));
    // Two hosts share blobs and refs only when these are on a server.
    if model == CrashModel::AckDurable {
        cases.add("then a GC, new host", then_gcs(lab, model, true));
    }
    cases.add_some("records", records(lab, model));
    cases.add("heals", heals(lab, model));
}

/// Values by their space and name.
type Values = Vec<(Space, String)>;

/// The values that can be damaged. A few of many are enough.
fn places(world: &dyn World, most: usize) -> Check<Values> {
    let f = world.faults().ok_or("no faults")?;
    let mut out = Vec::new();
    for space in [Space::Blob, Space::Local, Space::Ref] {
        let names = f.names(space);
        let step = names.len().div_ceil(most).max(1);
        out.extend(names.into_iter().step_by(step).map(|n| (space, n)));
    }
    Ok(out)
}

/// How a process leaves the store.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Left {
    /// It ends after a commit.
    Ended,
    /// The same, and the machine crashes.
    Crashed,
    /// A stream still ran at the commit, and the process ended in it.
    InStream,
    /// A stream gave an error before the put and the commit.
    AfterStreamError,
    /// It ends after a barrier and an fsync. The next session reads the
    /// objects and commits a head that needs them.
    AfterBarrier,
}

const LEFT: [Left; 5] = [
    Left::Ended,
    Left::Crashed,
    Left::InStream,
    Left::AfterStreamError,
    Left::AfterBarrier,
];

/// The bytes of the stream. A design may store a short one like an object.
const STREAM: u64 = 300_000;

type Store = (Arc<dyn World>, Vec<Vec<u8>>);

fn stream(s: &dyn Session) -> lab_facade::Result<()> {
    s.write_stream(&mut SeededSource::new(4, STREAM)).map(drop)
}

/// The changing calls of a stream, in order, with no repeats.
fn stream_calls(lab: &Lab, model: CrashModel) -> Check<(usize, Vec<(Space, &'static str)>)> {
    let view = View::of(&lab.new_world(model));
    let s = writer(lab, &view.world())?;
    view.watch(None);
    stream(&*s).say("write_stream")?;
    let mut out = Vec::new();
    let all = view.calls();
    for c in &all {
        let read = ["get", "get_range", "read_at", "len", "list", "head", "read"];
        if !read.contains(&c.1) && !out.contains(c) {
            out.push(*c);
        }
    }
    Ok((all.len(), out))
}

/// Leaves a store with the head 1 and one committed set. `at` is the call of
/// the stream where the process stops or an error comes. `None`: it never
/// came.
fn left(lab: &Lab, model: CrashModel, how: Left, at: usize) -> Check<Option<Store>> {
    let world = lab.new_world(model);
    let view = View::of(&world);
    let set = objects(1, N, LEN);
    let s = writer(lab, &view.world())?;
    match how {
        Left::Ended | Left::Crashed => {
            put(&*s, &set)?;
            next_head(&*s, 1)?;
        }
        Left::InStream => {
            let (_, done, way) = beside(
                &view,
                at as u64,
                SAME,
                || stream(&*s),
                || {
                    let done = put(&*s, &set).and_then(|()| next_head(&*s, 1).map(drop));
                    view.end();
                    done
                },
            );
            done?;
            if way == Beside::NotStopped {
                return Ok(None);
            }
        }
        Left::AfterStreamError => {
            let (_, calls) = stream_calls(lab, model)?;
            let Some((space, op)) = calls.get(at).copied() else {
                return Ok(None);
            };
            let f = faults(&world)?;
            // One error, or so many that a design that tries again ends too.
            let mut failed = false;
            for (n, times) in [(4, 1), (5, 1000)] {
                let rule = FaultRule {
                    space,
                    op,
                    fault: Fault::Transient,
                    skip: 0,
                    times,
                };
                if failed || f.inject(rule).is_err() {
                    break;
                }
                let mut source = SeededSource::new(n, STREAM);
                failed = s.write_stream(&mut source).is_err();
                f.clear();
            }
            if !failed {
                return Ok(None);
            }
            put(&*s, &set)?;
            next_head(&*s, 1)?;
        }
        Left::AfterBarrier => {
            put(&*s, &set)?;
            s.barrier().say("barrier")?;
            s.log_append(&record(1)).say("log_append")?;
            s.fsync().say("fsync")?;
        }
    }
    drop(s);
    if how == Left::Crashed {
        world.crash();
    }
    if how == Left::AfterBarrier {
        let s = writer(lab, &world)?;
        if replay(&*s)? != [record(1)] {
            return Err("the next session does not replay the record".into());
        }
        all_there(&*s, &set, "the next session")?;
        next_head(&*s, 1)?;
    }
    Ok(Some((world, set)))
}

/// Opens a damaged store in each way and looks.
fn opens(lab: &Lab, world: &Arc<dyn World>, set: &[Vec<u8>], what: &str) -> Check {
    for mode in [OpenMode::Reader, OpenMode::Writer, OpenMode::Reader] {
        match lab.candidate.open(world, mode) {
            Ok(s) => look(&*s, 1, set, &format!("{mode:?}"))?,
            Err(e) if e.kind == ErrorKind::Corrupt => weakness(
                PROPERTY.name,
                &format!("{what} stops the open as {mode:?}: {e}"),
            ),
            Err(e) => return Err(format!("open as {mode:?} gave {e}, not Corrupt")),
        }
    }
    Ok(())
}

fn after(lab: &Lab, model: CrashModel, how: Left) -> Check<bool> {
    const HARM: [Harm; 4] = [
        Harm::Half,
        Harm::LastByte,
        Harm::FlipFirst,
        Harm::FlipMiddle,
    ];
    let ats: Vec<usize> = match how {
        Left::InStream => {
            let (calls, _) = stream_calls(lab, model)?;
            // The last call is the one that makes it visible, or the fence.
            stops(calls, 3).into_iter().map(|n| n as usize).collect()
        }
        Left::AfterStreamError => vec![0, 1, 2, 3, 4],
        _ => vec![0],
    };
    // A stream is slow, and it has more orders.
    let (harms, most) = match ats.len() {
        1 => (&HARM[..], 6),
        _ => (&HARM[..1], 4),
    };
    let mut ran = false;
    let mut bad = Vec::new();
    for at in ats {
        let Some((world, _)) = left(lab, model, how, at)? else {
            continue;
        };
        for place in 0..places(&*world, most)?.len() {
            for what in harms.iter().copied() {
                let Some((world, set)) = left(lab, model, how, at)? else {
                    continue;
                };
                // Names can differ from store to store.
                let Some((space, name)) = places(&*world, most)?.into_iter().nth(place) else {
                    continue;
                };
                if !harm(&*world, space, &name, what)? {
                    continue;
                }
                ran = true;
                let text = format!("{what:?} of {space:?} {name}");
                if let Err(e) = opens(lab, &world, &set, &text) {
                    bad.push(format!("stream call {at}, {text}: {e}"));
                }
            }
        }
    }
    match bad.first() {
        None => Ok(ran),
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
    }
}

/// The places of the objects that can be read. The others give Corrupt: every
/// other answer is wrong.
fn readable(s: &dyn Session, set: &[Vec<u8>], what: &str) -> Check<Vec<usize>> {
    let mut out = Vec::new();
    for (i, id) in ids(set).into_iter().enumerate() {
        let mut got = None;
        let read = s.get(&[id], Exec::Host, &mut |_, d| {
            got = d.map(<[u8]>::to_vec);
            Ok(())
        });
        match read {
            Err(e) if e.kind == ErrorKind::Corrupt => {}
            Err(e) => return Err(format!("{what}: get of live object {i} gave {e}")),
            Ok(()) if got.is_none() => {
                return Err(format!("{what}: live object {i} does not exist"));
            }
            Ok(()) if got.as_ref() != Some(&set[i]) => {
                return Err(format!("{what}: live object {i} has wrong bytes"));
            }
            Ok(()) => out.push(i),
        }
    }
    Ok(out)
}

/// The objects at these places must be good.
fn still(s: &dyn Session, set: &[Vec<u8>], good: &[usize], what: &str) -> Check {
    let now = readable(s, set, what)?;
    match good.iter().find(|i| !now.contains(i)) {
        None => Ok(()),
        Some(i) => Err(format!(
            "{what}: live object {i} was good and is Corrupt now"
        )),
    }
}

/// A store whose first GC left dead objects beside live ones: what lives, what
/// dies in the next GC, and what is dead.
fn collected(lab: &Lab, world: &Arc<dyn World>) -> Check<[Vec<Vec<u8>>; 3]> {
    // What dies later is less than what lives, so the second GC of a design
    // that moves objects finds no reason to move them.
    let sets = [(1, N), (2, 2), (3, N)].map(|(k, n)| objects(k, n, LEN));
    let s = writer(lab, world)?;
    for i in 0..N {
        for set in &sets {
            if let Some(d) = set.get(i..=i) {
                put(&*s, d)?;
            }
        }
    }
    next_head(&*s, 1)?;
    let mut live = ids(&sets[0]);
    live.extend(ids(&sets[1]));
    gc(&*s, &live)?;
    next_head(&*s, 2)?;
    s.close().say("close")?;
    Ok(sets)
}

/// Damage, then a Writer that commits and collects. `None`: nothing was
/// damaged, or the store did not open.
fn then_gc(
    lab: &Lab,
    model: CrashModel,
    new_host: bool,
    place: usize,
    what: Harm,
) -> Check<Option<()>> {
    let world = lab.new_world(model);
    let [live, dies, _] = collected(lab, &world)?;
    world.crash();
    let Some((space, name)) = places(&*world, 12)?.into_iter().nth(place) else {
        return Ok(None);
    };
    if (new_host && space == Space::Local) || !harm(&*world, space, &name, what)? {
        return Ok(None);
    }
    let of = |e: String| format!("{what:?} of {space:?} {name}: {e}");
    let view = match new_host {
        true => View::of_host(&world, &lab.new_world(model)),
        false => View::of(&world),
    };
    let s = match lab.candidate.open(&view.world(), OpenMode::Writer) {
        Ok(s) => s,
        Err(e) if e.kind == ErrorKind::Corrupt => return Ok(None),
        Err(e) => return Err(of(format!("open gave {e}"))),
    };
    let good = readable(&*s, &live, "after the open").map_err(of)?;
    readable(&*s, &dies, "after the open").map_err(of)?;
    if good.is_empty() && space == Space::Local && model == CrashModel::AckDurable {
        // The objects are good, and another host can read them.
        weakness(
            PROPERTY.name,
            &format!("{what:?} of {space:?} {name}: no object can be read on this host"),
        );
    }
    // A call that finds the damage may refuse to go on.
    let calls = || -> lab_facade::Result<()> {
        for n in [3, 4] {
            let version = s.head()?.map(|(_, v)| v);
            s.commit(version.as_ref(), &head(n))?;
            let t = s.gc_begin()?;
            feed(&*s, t, &ids(&live))?;
            s.gc_finish(t, Exec::Auto)?;
        }
        Ok(())
    };
    match calls() {
        Err(e) if e.kind != ErrorKind::Corrupt => return Err(of(format!("a later call gave {e}"))),
        _ => {}
    }
    still(&*s, &live, &good, "after its GCs").map_err(of)?;
    drop(s);
    world.crash();
    match lab.candidate.open(&view.world(), OpenMode::Writer) {
        Ok(s) => still(&*s, &live, &good, "after its GCs and a crash").map_err(of)?,
        Err(e) if e.kind == ErrorKind::Corrupt => {}
        Err(e) => return Err(of(format!("the last open gave {e}"))),
    }
    Ok(Some(()))
}

fn then_gcs(lab: &Lab, model: CrashModel, new_host: bool) -> Check<bool> {
    let world = lab.new_world(model);
    collected(lab, &world)?;
    let count = places(&*world, 12)?.len();
    let mut ran = false;
    let mut bad = Vec::new();
    for what in [Harm::Empty, Harm::Half, Harm::FlipFirst, Harm::FlipLast] {
        for place in 0..count {
            match then_gc(lab, model, new_host, place, what) {
                Ok(r) => ran |= r.is_some(),
                Err(e) => bad.push(e),
            }
        }
    }
    match bad.first() {
        None => Ok(ran),
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
    }
}

const RECORDS: usize = 6;

/// Records of one size.
fn same_size(n: usize) -> Vec<u8> {
    [record(20), vec![n as u8; 8]].concat()
}

/// A store with synced records that no head covers, and what can be damaged.
fn recorded(lab: &Lab, model: CrashModel) -> Check<(Arc<dyn World>, Values)> {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    next_head(&*s, 1)?;
    for n in 0..RECORDS {
        s.log_append(&same_size(n)).say("log_append")?;
    }
    s.fsync().say("fsync")?;
    drop(s);
    world.crash();
    let f = faults(&world)?;
    let mut names = f.names(Space::Log);
    // The last one can be a record that a crash cut.
    names.pop();
    let mut all: Vec<_> = names.into_iter().map(|n| (Space::Log, n)).collect();
    for space in [Space::Local, Space::Blob] {
        all.extend(f.names(space).into_iter().map(|n| (space, n)));
    }
    Ok((world, all))
}

/// `None`: nothing of the store can be damaged.
fn records(lab: &Lab, model: CrashModel) -> Check<Option<bool>> {
    let want: Vec<Vec<u8>> = (0..RECORDS).map(same_size).collect();
    let count = recorded(lab, model)?.1.len();
    let mut ran = false;
    let mut bad = Vec::new();
    for place in 0..count {
        // Of the first half only, so the last record of a file stays good.
        for part in [0, 1, 3] {
            let (world, all) = recorded(lab, model)?;
            let Some((space, name)) = all.get(place) else {
                continue;
            };
            let len = match space {
                Space::Local => world.local().ok_or("no local")?.len(name).say("len")?,
                Space::Blob => {
                    let found = world.blobs().ok_or("no blobs")?.head(name).say("head")?;
                    found.map_or(0, |(len, _)| len)
                }
                // The length of a log record is not known here.
                _ => 160,
            };
            let at = len * part / 8;
            let of = format!("byte {at} of {space:?} {name} is wrong");
            if faults(&world)?.damage(*space, name, at).is_err() {
                continue;
            }
            ran = true;
            for mode in [OpenMode::Reader, OpenMode::Writer, OpenMode::Reader] {
                let s = match lab.candidate.open(&world, mode) {
                    Ok(s) => s,
                    Err(e) if e.kind == ErrorKind::Corrupt => {
                        weakness(
                            PROPERTY.name,
                            &format!("{of}: it stops the open as {mode:?}"),
                        );
                        continue;
                    }
                    Err(e) => {
                        bad.push(format!("{of}: open as {mode:?} gave {e}"));
                        continue;
                    }
                };
                let mut got = Vec::new();
                let read = s.replay(&mut |_, r| {
                    got.push(r.to_vec());
                    Ok(())
                });
                match read {
                    Ok(()) if got == want => {}
                    Ok(()) => bad.push(format!(
                        "{of}: {mode:?}: replay gave Ok with {} of {RECORDS} synced records",
                        got.iter().filter(|g| want.contains(g)).count()
                    )),
                    Err(e) if e.kind == ErrorKind::Corrupt => {}
                    Err(e) => bad.push(format!("{of}: {mode:?}: replay gave {e}")),
                }
            }
        }
    }
    match bad.first() {
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        None => Ok(ran.then_some(true)),
    }
}

/// When the damage goes away.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Heals {
    BeforeBegin,
    BeforeFeed,
    /// At this call of `gc_finish`.
    InFinish(u64),
}

/// Gives the calls of `gc_finish`, or `None` when there was nothing to heal.
fn heal(
    lab: &Lab,
    model: CrashModel,
    (place, what): (usize, Harm),
    when: Heals,
) -> Check<Option<usize>> {
    let world = lab.new_world(model);
    let [live, dead] = [1, 2].map(|k| objects(k, N, LEN));
    let s = writer(lab, &world)?;
    for i in 0..N {
        put(&*s, &live[i..=i])?;
        put(&*s, &dead[i..=i])?;
    }
    next_head(&*s, 1)?;
    s.close().say("close")?;
    drop(s);
    // An open ends what the first session left open.
    drop(writer(lab, &world)?);
    let f = faults(&world)?;
    let Some((space, name)) = places(&*world, 10)?.into_iter().nth(place) else {
        return Ok(None);
    };
    let len = match space {
        Space::Blob => {
            let found = world.blobs().ok_or("no blobs")?.head(&name).say("head")?;
            found.map_or(0, |(len, _)| len)
        }
        Space::Local => world.local().ok_or("no local")?.len(&name).say("len")?,
        _ => 0,
    };
    if len == 0 {
        return Ok(None);
    }
    let off = what.flip(len);
    let byte = || -> Option<u8> {
        let mut b = [0];
        let n = match space {
            Space::Blob => world.blobs()?.get_range(&name, off, &mut b),
            _ => world.local()?.read_at(&name, off, &mut b),
        };
        (n.ok()? == 1).then_some(b[0])
    };
    let right = byte();
    f.damage(space, &name, off).say("damage")?;
    let wrong = byte();
    // The same flip again makes the byte right. A value that the store has
    // replaced is left alone.
    let mend = || wrong != right && byte() == wrong && f.damage(space, &name, off).is_ok();
    let of = |e: String| format!("{space:?} {name}: {e}");
    let view = View::of(&world);
    let s = match lab.candidate.open(&view.world(), OpenMode::Writer) {
        Ok(s) => s,
        Err(e) if e.kind == ErrorKind::Corrupt => return Ok(None),
        Err(e) => return Err(of(format!("open gave {e}"))),
    };
    if byte() != wrong {
        return Ok(None);
    }
    if when == Heals::BeforeBegin {
        mend();
    }
    let Ok(t) = s.gc_begin() else {
        return Ok(None);
    };
    if when == Heals::BeforeFeed {
        mend();
    }
    if feed(&*s, t, &ids(&live)).is_err() {
        return Ok(None);
    }
    let at = match when {
        Heals::InFinish(at) => at,
        _ => u64::MAX,
    };
    let absent = ObjId::of(b"an object that nobody stored");
    let mut good = Vec::new();
    let _ = beside(
        &view,
        at,
        SAME,
        || s.gc_finish(t, Exec::Auto).map(drop),
        || {
            if at == u64::MAX {
                return;
            }
            mend();
            // A get of what is not there makes a design look again.
            let _ = s.get(&[absent], Exec::Host, &mut |_, _| Ok(()));
            good = readable(&*s, &live, "").unwrap_or_default();
        },
    );
    let calls = view.calls().len();
    still(&*s, &live, &good, "after the GC").map_err(of)?;
    drop(s);
    world.crash();
    match lab.candidate.open(&world, OpenMode::Writer) {
        Ok(s) => still(&*s, &live, &good, "after the GC and a crash").map_err(of)?,
        Err(e) if e.kind == ErrorKind::Corrupt => {}
        Err(e) => return Err(of(format!("the last open gave {e}"))),
    }
    Ok(Some(calls))
}

fn heals(lab: &Lab, model: CrashModel) -> Check<bool> {
    let mut ran = false;
    let mut bad = Vec::new();
    for place in 0..20 {
        for what in [Harm::FlipFirst, Harm::FlipLast] {
            let mut one = |when| match heal(lab, model, (place, what), when) {
                Ok(r) => r,
                Err(e) => {
                    bad.push(format!("{what:?}, {when:?}: {e}"));
                    None
                }
            };
            if one(Heals::BeforeBegin).is_none() {
                continue;
            }
            ran = true;
            let calls = one(Heals::BeforeFeed).unwrap_or(0);
            for at in stops(calls, 6) {
                one(Heals::InFinish(at));
            }
        }
    }
    match bad.first() {
        None => Ok(ran),
        Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
    }
}
