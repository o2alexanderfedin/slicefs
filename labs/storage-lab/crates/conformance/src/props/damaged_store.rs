//! A stored blob, ref or local file is damaged after a commit, when no session
//! is open: it is shorter, or one byte is wrong. No crash explains it, because
//! all of it was durable.
//!
//! An open then works, or it gives Corrupt. Corrupt is a weakness and no Fail:
//! the rest of the store is good but nobody can reach it. After an open that
//! works, the head is the committed one and each committed object gives its
//! bytes or Corrupt. It is never "does not exist" and never wrong bytes.
//!
//! The first cases close the store well. `damaged_more` has the others:
//!
//! - `after`: a process leaves the store in another way. It ends with no new
//!   open, or in a stream that still ran at the commit, or after a stream with
//!   an error, or after a barrier that the next session builds on.
//! - `then a GC`: the store had a GC before the damage. A Writer opens it,
//!   commits and runs GCs. A live object that it could read before can be read
//!   after. `new host`: with an empty log and an empty local space.
//! - `records`: a byte of a synced record is wrong, and more records come
//!   after it. The replay gives all records, or Corrupt. The last record stays
//!   good: one with a wrong end looks like one that a crash cut.
//! - `heals`: the damage goes away during a GC. The live set survives.

use super::common::{Cases, Check, Say, head, head_number, ids, objects, put, weakness, writer};
use crate::{BOTH, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, ErrorKind, Exec, OpenMode, PutCond, SeededSource, Session, Space, Verdict, World,
};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "damaged_store",
    rule: "A committed blob, ref or local file that is shorter or has a wrong byte never makes a committed object or the head not exist, or a synced record go, and a GC after it removes no live object; an open gives Corrupt or works",
    backends: &[Backend::FaultWorld],
    models: BOTH,
    run,
};

pub(super) const N: usize = 5;
pub(super) const LEN: usize = 700;

/// The damage.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Harm {
    /// Cut to nothing.
    Empty,
    /// Cut to 10 bytes.
    Start,
    /// Cut to one half.
    Half,
    /// The last byte is gone.
    LastByte,
    /// One byte is wrong: in the first quarter, in the middle, at the end.
    FlipFirst,
    FlipMiddle,
    FlipLast,
}

const HARMS: [Harm; 7] = [
    Harm::Empty,
    Harm::Start,
    Harm::Half,
    Harm::LastByte,
    Harm::FlipFirst,
    Harm::FlipMiddle,
    Harm::FlipLast,
];

impl Harm {
    /// The length after a cut.
    fn cut(self, len: u64) -> Option<u64> {
        match self {
            Harm::Empty => Some(0),
            Harm::Start => Some(10.min(len / 2)),
            Harm::Half => Some(len / 2),
            Harm::LastByte => Some(len - 1),
            _ => None,
        }
    }

    pub(super) fn flip(self, len: u64) -> u64 {
        match self {
            Harm::FlipFirst => len / 8,
            Harm::FlipMiddle => len / 2,
            _ => len - 1,
        }
    }
}

/// The objects of the two commits.
type Sets = [Vec<Vec<u8>>; 2];

/// A store with a head, objects in two commits, and a stream. No session is
/// open, and the world has been opened and closed once more.
fn store(lab: &Lab, model: CrashModel) -> Check<(Arc<dyn World>, Sets)> {
    let world = lab.new_world(model);
    let sets = [1, 2].map(|k| objects(k, N, LEN));
    let s = writer(lab, &world)?;
    put(&*s, &sets[0])?;
    let v = s.commit(None, &head(1)).say("commit")?;
    s.write_stream(&mut SeededSource::new(4, 50_000))
        .say("write_stream")?;
    put(&*s, &sets[1])?;
    s.commit(Some(&v), &head(2)).say("commit")?;
    s.close().say("close")?;
    drop(s);
    // Each kind of open leaves its own files. All of it must be durable.
    world.crash();
    let s = writer(lab, &world)?;
    let v = s.head().say("head")?.map(|(_, v)| v);
    s.commit(v.as_ref(), &head(3)).say("commit")?;
    s.close().say("close")?;
    drop(s);
    world.crash();
    Ok((world, sets))
}

/// Damages one value for good. False: the damage changes nothing.
pub(super) fn harm(world: &dyn World, space: Space, name: &str, harm: Harm) -> Check<bool> {
    let Some(f) = world.faults() else {
        return Ok(false);
    };
    match space {
        Space::Blob => {
            let blobs = world.blobs().ok_or("no blobs")?;
            let Some((len, _)) = blobs.head(name).say("head")? else {
                return Ok(false);
            };
            if len == 0 {
                return Ok(false);
            }
            match harm.cut(len) {
                Some(cut) => {
                    let mut data = vec![0; cut as usize];
                    blobs.get_range(name, 0, &mut data).say("get_range")?;
                    blobs.put(name, &data, PutCond::Always).say("put")?;
                    blobs.sync().say("sync")?;
                }
                None => f.damage(space, name, harm.flip(len)).say("damage")?,
            }
        }
        Space::Local => {
            let local = world.local().ok_or("no local space")?;
            let len = local.len(name).say("len")?;
            if len == 0 {
                return Ok(false);
            }
            match harm.cut(len) {
                Some(cut) => {
                    local.set_len(name, cut).say("set_len")?;
                    local.sync(name).say("sync")?;
                    local.sync_dir().say("sync_dir")?;
                }
                None => f.damage(space, name, harm.flip(len)).say("damage")?,
            }
        }
        Space::Ref => {
            if harm.cut(1).is_some() {
                // A ref is never cut.
                return Ok(false);
            }
            let refs = world.refs().ok_or("no refs")?;
            let len = refs.get(name).say("get")?.map_or(0, |(d, _)| d.len());
            if len == 0 {
                return Ok(false);
            }
            f.damage(space, name, harm.flip(len as u64)).say("damage")?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Checks one open session.
pub(super) fn look(s: &dyn Session, number: usize, all: &[Vec<u8>], how: &str) -> Check {
    match s.head() {
        Ok(Some(_)) => {
            if head_number(s)?.0 != number {
                return Err(format!("{how}: an older head came back"));
            }
        }
        Ok(None) => return Err(format!("{how}: the head is gone with no error")),
        Err(e) if e.kind == ErrorKind::Corrupt => {}
        Err(e) => return Err(format!("{how}: head gave {e}")),
    }
    for (i, id) in ids(all).into_iter().enumerate() {
        let mut got = None;
        let read = s.get(&[id], Exec::Host, &mut |_, d| {
            got = Some(d.map(<[u8]>::to_vec));
            Ok(())
        });
        match (read, got) {
            (Err(e), _) if e.kind == ErrorKind::Corrupt => {}
            (Err(e), _) => return Err(format!("{how}: get of object {i} gave {e}")),
            (Ok(()), Some(Some(d))) if d == all[i] => {}
            (Ok(()), Some(Some(_))) => return Err(format!("{how}: object {i} has wrong bytes")),
            (Ok(()), _) => {
                return Err(format!(
                    "{how}: committed object {i} does not exist, with no error"
                ));
            }
        }
        let mut out = Vec::new();
        match s.verify(&[id], Exec::Host, &mut out) {
            Ok(()) if out == [Verdict::Missing] => {
                return Err(format!("{how}: verify says Missing for object {i}"));
            }
            Ok(()) => {}
            Err(e) if e.kind == ErrorKind::Corrupt => {}
            Err(e) => return Err(format!("{how}: verify of object {i} gave {e}")),
        }
    }
    Ok(())
}

/// The value is the one at this place of the list of its own store: names can
/// differ from store to store. Gives false when the damage changes nothing.
fn one(lab: &Lab, model: CrashModel, space: Space, place: usize, what: Harm) -> Check<bool> {
    let (world, sets) = store(lab, model)?;
    let names = world.faults().map_or(Vec::new(), |f| f.names(space));
    let Some(name) = names.get(place) else {
        return Ok(false);
    };
    if !harm(&*world, space, name, what)? {
        return Ok(false);
    }
    let of = |e: String| format!("{space:?} {name}: {e}");
    // The Writer comes last: it may change the store.
    for mode in [OpenMode::Reader, OpenMode::Writer, OpenMode::Reader] {
        match lab.candidate.open(&world, mode) {
            Ok(s) => look(&*s, 3, &sets.concat(), &format!("{mode:?}")).map_err(of)?,
            Err(e) if e.kind == ErrorKind::Corrupt => {
                weakness(
                    PROPERTY.name,
                    &format!("{what:?} of {space:?} {name} stops the open as {mode:?}: {e}"),
                );
            }
            Err(e) => return Err(of(format!("open as {mode:?} gave {e}, not Corrupt"))),
        }
    }
    Ok(true)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    let (world, _) = match store(lab, model) {
        Ok(s) => s,
        Err(e) => return Outcome::Fail(e),
    };
    let Some(f) = world.faults() else {
        return Outcome::NotRun("the world has no faults".into());
    };
    for what in HARMS {
        let mut ran = false;
        let mut bad = Vec::new();
        for space in [Space::Blob, Space::Local, Space::Ref] {
            for place in some(f.names(space).len()) {
                match one(lab, model, space, place, what) {
                    Ok(r) => ran |= r,
                    Err(e) => bad.push(e),
                }
            }
        }
        let r = match bad.first() {
            None => Ok(ran),
            Some(e) => Err(format!("{e} (and {} more)", bad.len() - 1)),
        };
        cases.add(&format!("{what:?}"), r);
    }
    super::damaged_more::add(lab, model, &mut cases);
    cases.outcome()
}

/// The places to damage. A few of many are enough: names next to each other
/// are of one kind.
fn some(count: usize) -> impl Iterator<Item = usize> {
    const MOST: usize = 16;
    (0..count).step_by(count.div_ceil(MOST).max(1))
}
