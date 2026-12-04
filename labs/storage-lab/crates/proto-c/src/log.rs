//! The write log of this host.
//!
//! Each record is in a frame with the name of the log and the epoch of its
//! writer. The name is the epoch that made the log, and no epoch comes twice.
//!
//! - A Writer takes the log over with a `Start` frame. A frame of an older
//!   epoch after it came late and does not count. The older session sees the
//!   `Start` before its own frame and gives CasConflict.
//! - Then the Writer writes each record that no head covers once more, and an
//!   `End` frame. So a record that a failed sync lost is saved by the next
//!   sync. Without the `End` the copies do not count.
//!   The `End` has their number: when a failed sync of another session lost one
//!   of them, the copies do not count either.
//! - The head has one covered position for each log. A position of one log
//!   says nothing about another log.
//! - After the `End` the frames before the `Start` go, when its sync is sure.
//! - One durable frame always stays, so the log keeps its name.

use crate::lower::{Journal, Roots};
use crate::pack::{corrupt, short_hash, u32_at, u64_at};
use crate::root::{self, Cover, HeadValue, err};
use crate::syncs::Sure;
use lab_facade::{Epoch, ErrorKind, Lsn, Result, StoreError};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// A frame: length u32, a check of the length u32, hash 16, then kind u8, log
/// u64, epoch u64 and the record. A cut frame is shorter than its length says;
/// a wrong one has a wrong hash.
const FRAME: usize = 24;
const BODY: usize = 17;
/// Makes a wrong length look wrong.
const LEN_CHECK: u32 = 0x5a3c_96e1;
/// The takeovers that a head remembers.
const STARTS: usize = 16;
/// A commit syncs the log when more covered frames than this stay.
const STAY: u64 = 4096;

const RECORD: u8 = 0;
const START: u8 = 1;
const COPY: u8 = 2;
const END: u8 = 3;

struct Frame<'a> {
    kind: u8,
    log: u64,
    epoch: u64,
    rec: &'a [u8],
}

/// `None`: the write of it was cut.
fn parse(f: &[u8]) -> Result<Option<Frame<'_>>> {
    if f.len() < FRAME {
        return Ok(None);
    }
    let len = u32_at(f, 0);
    if u32_at(f, 4) != len ^ LEN_CHECK {
        return Err(corrupt("log"));
    }
    let data = &f[FRAME..];
    if data.len() < len as usize {
        return Ok(None);
    }
    if data.len() > len as usize || data.len() < BODY || short_hash(data) != f[8..FRAME] {
        return Err(corrupt("log"));
    }
    Ok(Some(Frame {
        kind: data[0],
        log: u64_at(data, 1),
        epoch: u64_at(data, 9),
        rec: &data[BODY..],
    }))
}

fn framed(kind: u8, log: u64, epoch: u64, rec: &[u8]) -> Vec<u8> {
    let mut data = vec![kind];
    data.extend_from_slice(&log.to_le_bytes());
    data.extend_from_slice(&epoch.to_le_bytes());
    data.extend_from_slice(rec);
    let len = data.len() as u32;
    let mut f = len.to_le_bytes().to_vec();
    f.extend_from_slice(&(len ^ LEN_CHECK).to_le_bytes());
    f.extend_from_slice(&short_hash(&data));
    f.extend(data);
    f
}

/// The name of the log, or `None` for a log with no frame.
fn name(j: &dyn Journal) -> Result<Option<u64>> {
    let mut out = None;
    j.read(Lsn(0), &mut |_, f| {
        out = parse(f)?.map(|f| f.log);
        Ok(out.is_none())
    })?;
    Ok(out)
}

/// Positions follow each other, so a hole means that frames were dropped
/// while the log was read.
#[derive(Default)]
struct Walk {
    first: Option<u64>,
    next: Option<u64>,
    hole: bool,
}

impl Walk {
    fn step(&mut self, l: u64) -> bool {
        self.first.get_or_insert(l);
        self.hole |= self.next.is_some_and(|n| n != l);
        self.next = Some(l + 1);
        !self.hole
    }
}

/// Gives the frames that count, up to a position or a hole.
fn frames(
    j: &dyn Journal,
    c: &Cover,
    to: u64,
    walk: &mut Walk,
    f: &mut dyn FnMut(u64, &Frame<'_>) -> Result<()>,
) -> Result<()> {
    let from = c.open.iter().copied().fold(c.covered, u64::min);
    let mut newest = c.epoch;
    j.read(Lsn(from), &mut |l, bytes| {
        if l.0 >= to || !walk.step(l.0) {
            return Ok(false);
        }
        let Some(frame) = parse(bytes)?.filter(|x| x.log == c.id) else {
            return Ok(true);
        };
        if l.0 < c.covered {
            if c.open.contains(&l.0) {
                f(l.0, &frame)?;
            }
        } else if frame.epoch >= newest {
            newest = frame.epoch;
            f(l.0, &frame)?;
        }
        Ok(true)
    })
}

/// The last takeover that ended, and the places of all takeovers.
#[derive(Default)]
struct Plan {
    /// The epoch, and the places of its `Start` and its `End`.
    done: Option<(u64, u64, u64)>,
    starts: Vec<(u64, u64)>,
}

fn plan(j: &dyn Journal, c: &Cover, to: u64, walk: &mut Walk) -> Result<Plan> {
    let mut p = Plan::default();
    let mut copies = 0u64;
    frames(j, c, to, walk, &mut |l, f| {
        match (f.kind, p.starts.last()) {
            (START, _) => {
                p.starts.push((f.epoch, l));
                copies = 0;
            }
            (COPY, Some((e, _))) if *e == f.epoch => copies += 1,
            (END, Some((e, start))) if *e == f.epoch && f.rec == copies.to_le_bytes() => {
                p.done = Some((*e, *start, l));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(p)
}

/// Gives the records that no head covers.
fn records(
    j: &dyn Journal,
    c: &Cover,
    p: &Plan,
    to: u64,
    walk: &mut Walk,
    out: &mut dyn FnMut(u64, &[u8]) -> Result<()>,
) -> Result<()> {
    frames(j, c, to, walk, &mut |l, f| {
        let counts = match (f.kind, p.done) {
            (COPY, Some((e, start, end))) => f.epoch == e && l > start && l < end,
            (RECORD, Some((_, _, end))) => l > end,
            (RECORD, None) => true,
            _ => false,
        };
        match counts {
            true => out(l, f.rec),
            false => Ok(()),
        }
    })
}

/// The tries of a replay beside other sessions.
const TRIES: usize = 8;

/// Gives the records of the log of this host that the head does not cover.
///
/// A Writer beside this can take the log over and drop what it copied. Then
/// this reads again from the start and leaves out what it gave. When a commit
/// covers what was given, the rest is gone, and this gives Transient.
pub fn replay(
    j: &dyn Journal,
    head: &dyn Fn() -> Result<HeadValue>,
    out: &mut dyn FnMut(Lsn, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut given = 0u64;
    let mut of: Option<Cover> = None;
    for _ in 0..TRIES {
        let before = head()?;
        let id = name(j)?;
        let c = before.cover(id.unwrap_or_default());
        if given > 0 && of.as_ref() != Some(&c) {
            break;
        }
        let mut walk = Walk::default();
        let p = plan(j, &c, u64::MAX, &mut walk)?;
        // What the plan saw belongs to this head.
        if walk.hole || head()?.cover(c.id) != c || name(j)? != id {
            continue;
        }
        if id.is_none() {
            return Ok(());
        }
        // The same frames must be there again.
        let mut walk = Walk {
            first: None,
            next: walk.first,
            hole: false,
        };
        let mut n = 0;
        records(j, &c, &p, u64::MAX, &mut walk, &mut |l, rec| {
            n += 1;
            if n <= given {
                return Ok(());
            }
            given = n;
            out(Lsn(l), rec)
        })?;
        if !walk.hole {
            return Ok(());
        }
        of = Some(c);
    }
    err(ErrorKind::Transient, "replay")
}

/// An append that runs: 0, then the position and 1, or `GONE`.
type Running = Arc<AtomicU64>;
const GONE: u64 = u64::MAX;

struct State {
    /// The position after the last frame of this session.
    end: u64,
    /// A frame of this session that is durable.
    durable: u64,
    running: BTreeMap<u64, Running>,
    next: u64,
}

/// The log of a Writer.
pub struct Log {
    journal: Arc<dyn Journal>,
    roots: Arc<dyn Roots>,
    id: u64,
    epoch: u64,
    starts: Vec<(u64, u64)>,
    state: Mutex<State>,
    placed: Condvar,
}

impl Log {
    /// Takes the log over. After Ok each record that no head covers is
    /// durable.
    pub fn open(
        journal: Arc<dyn Journal>,
        roots: Arc<dyn Roots>,
        head: &HeadValue,
    ) -> Result<Self> {
        let (j, epoch) = (&*journal, head.epoch);
        let mut id = name(j)?.unwrap_or(epoch);
        let (start, c) = loop {
            let at = j.append(&framed(START, id, epoch, &[]))?.0;
            let first = name(j)?.unwrap_or(id);
            if first != id {
                // Another Writer named the log first.
                id = first;
                continue;
            }
            let c = head.cover(id);
            if at >= c.covered {
                break (at, c);
            }
            // A crash lost covered records. A new record must not get the
            // position of one of them.
            j.drop_before(Lsn(c.covered))?;
        };
        let p = plan(j, &c, start, &mut Walk::default())?;
        let mut last = start;
        let mut copies = 0u64;
        records(j, &c, &p, start, &mut Walk::default(), &mut |_, rec| {
            copies += 1;
            j.append(&framed(COPY, id, epoch, rec)).map(drop)
        })?;
        if copies > 0 {
            last = j.append(&framed(END, id, epoch, &copies.to_le_bytes()))?.0;
        }
        let sure = j.sync()? == Sure::Yes;
        // The frames before the start have no use now. When a newer Writer
        // took the log over before the end, it needs them.
        let mut passed = false;
        j.read(Lsn(0), &mut |l, f| {
            let f = parse(f)?.filter(|f| f.log == id);
            passed |= l.0 < last && f.is_some_and(|f| f.epoch > epoch);
            Ok(l.0 < last && !passed)
        })?;
        if passed {
            return err(ErrorKind::CasConflict, "open");
        }
        if sure {
            j.drop_before(Lsn(start))?;
        }
        let mut starts = c.starts;
        starts.extend(p.starts);
        starts.push((epoch, start));
        starts.sort_unstable();
        starts.dedup();
        starts.drain(..starts.len().saturating_sub(STARTS));
        Ok(Log {
            journal,
            roots,
            id,
            epoch,
            starts,
            state: Mutex::new(State {
                end: last + 1,
                // The frames before the start stay until a sync is sure.
                durable: if sure { last } else { 0 },
                running: BTreeMap::new(),
                next: 0,
            }),
            placed: Condvar::new(),
        })
    }

    /// Adds a record. CasConflict: a newer Writer took the log over first, so
    /// nobody replays the record.
    pub fn append(&self, rec: &[u8]) -> Result<Lsn> {
        let run = Running::default();
        let (token, end) = {
            let mut st = self.state.lock().unwrap();
            let token = st.next;
            st.next += 1;
            st.running.insert(token, run.clone());
            (token, st.end)
        };
        // The end is from before this check. So each takeover that this check
        // does not see has a place after it.
        let r = root::check(&*self.roots, Epoch(self.epoch)).and_then(|_| {
            let f = framed(RECORD, self.id, self.epoch, rec);
            self.journal.append(&f)
        });
        let place = r.as_ref().map_or(GONE, |l| l.0 + 1);
        run.store(place, Ordering::SeqCst);
        self.placed.notify_all();
        // The record is there. So only a newer Writer makes sure that it does
        // not count.
        let unsure = |e: StoreError| match e.kind {
            ErrorKind::CasConflict => e,
            _ => StoreError::with(ErrorKind::Ambiguous, "log_append", e),
        };
        let r = r.and_then(|l| self.in_time(end, l.0).map(|()| l).map_err(unsure));
        let mut st = self.state.lock().unwrap();
        if place != GONE {
            st.end = st.end.max(place);
        }
        st.running.remove(&token);
        r
    }

    /// After Ok each record before is durable.
    pub fn sync(&self) -> Result<()> {
        let end = self.state.lock().unwrap().end;
        if self.journal.sync()? == Sure::Yes {
            let mut st = self.state.lock().unwrap();
            st.durable = st.durable.max(end.saturating_sub(1));
        }
        Ok(())
    }

    /// The frame of this session at `at` is before each takeover of a newer
    /// epoch. Nothing is known of the frames from `from` on.
    fn in_time(&self, from: u64, at: u64) -> Result<()> {
        let (mut next, mut late, mut gap) = (from, false, false);
        let mut there = at == from;
        if !there {
            self.journal.read(Lsn(from), &mut |l, f| {
                if l.0 >= at {
                    there = l.0 == at;
                    return Ok(false);
                }
                gap |= l.0 != next;
                next = l.0 + 1;
                if let Some(f) = parse(f)? {
                    late |= f.kind == START && f.log == self.id && f.epoch > self.epoch;
                }
                Ok(true)
            })?;
            gap |= next != at;
        }
        if !late && gap {
            // Frames were dropped. After a commit the head knows where the
            // takeovers were. An open keeps its own start.
            let head = root::load(&*self.roots)?
                .map(|(v, _)| v)
                .unwrap_or_default();
            let c = head.cover(self.id);
            if c.epoch <= self.epoch {
                return match there {
                    true => Ok(()),
                    false => err(ErrorKind::Ambiguous, "log_append"),
                };
            }
            if c.starts.first().is_none_or(|s| s.0 > self.epoch) {
                return err(ErrorKind::Ambiguous, "log_append");
            }
            late = c.starts.iter().any(|(e, l)| *e > self.epoch && *l < at);
        }
        match late {
            true => err(ErrorKind::CasConflict, "log_append"),
            false => Ok(()),
        }
    }

    /// What a commit that starts now covers: each record whose append has
    /// returned.
    pub fn cover(&self) -> Cover {
        let mut st = self.state.lock().unwrap();
        let end = st.end;
        let running: Vec<Running> = st.running.values().cloned().collect();
        let places = || running.iter().map(|r| r.load(Ordering::SeqCst));
        while places().any(|p| p == 0) {
            let wait = std::time::Duration::from_millis(1);
            st = self.placed.wait_timeout(st, wait).unwrap().0;
        }
        let open = places().filter(|p| *p != GONE && *p <= end);
        let mut open: Vec<u64> = open.map(|p| p - 1).collect();
        open.sort_unstable();
        Cover {
            id: self.id,
            epoch: self.epoch,
            covered: end,
            open,
            starts: self.starts.clone(),
        }
    }

    /// Too many frames stay because none of the newer ones is durable.
    pub fn wants_sync(&self, c: &Cover) -> bool {
        c.covered > self.state.lock().unwrap().durable + STAY
    }

    /// Drops what a published head covers, but not the last durable frame.
    pub fn drop_covered(&self, c: &Cover) -> Result<()> {
        let durable = self.state.lock().unwrap().durable;
        let last = c.covered.saturating_sub(1);
        let to = c.open.iter().copied().fold(last, u64::min);
        self.journal.drop_before(Lsn(to.min(durable)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A commit while an append runs does not cover its record. The record
    /// is there after an open too, once.
    #[test]
    fn an_append_that_runs_is_not_covered() {
        use lab_facade::{CrashModel, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let low =
            Arc::new(crate::lower::Spaces::new(&world, lab_facade::OpenMode::Writer).unwrap());
        let open = || {
            let head = root::take_epoch(&*low).unwrap();
            let log = Log::open(low.clone(), low.clone(), &head).unwrap();
            (head, log)
        };
        let (mut head, log) = open();
        let first = log.append(b"runs").unwrap();
        log.append(b"returned").unwrap();
        // The first append has its place, but it has not returned.
        let run = Arc::new(AtomicU64::new(first.0 + 1));
        log.state.lock().unwrap().running.insert(99, run);
        let cover = log.cover();
        head.set_cover(cover.clone());
        let (old, version) = root::load(&*low).unwrap().unwrap();
        root::publish(&*low, &version, &old, &head).unwrap();
        log.drop_covered(&cover).unwrap();
        let left = |head: &HeadValue| {
            let mut out = Vec::new();
            replay(&*low, &|| Ok(head.clone()), &mut |_, r| {
                out.push(r.to_vec());
                Ok(())
            })
            .unwrap();
            out
        };
        assert_eq!(left(&head), [b"runs"]);
        for _ in 0..3 {
            let (head, _) = open();
            assert_eq!(left(&head), [b"runs"]);
        }
        // Opens with no commit do not make the log grow.
        let frames = || {
            let mut n = 0;
            low.read(Lsn(0), &mut |_, _| {
                n += 1;
                Ok(true)
            })
            .unwrap();
            n
        };
        let before = frames();
        open();
        assert_eq!(frames(), before);
        // When it has returned, the next commit covers it.
        let (mut head, log) = open();
        head.set_cover(log.cover());
        assert!(left(&head).is_empty());
    }

    /// A failed sync of another session can lose a copy and not the `End`.
    /// Then the records before the takeover count.
    #[test]
    fn an_end_with_a_lost_copy_does_not_count() {
        use lab_facade::{CrashModel, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let low =
            Arc::new(crate::lower::Spaces::new(&world, lab_facade::OpenMode::Writer).unwrap());
        let head = root::take_epoch(&*low).unwrap();
        let log = Log::open(low.clone(), low.clone(), &head).unwrap();
        log.append(b"first").unwrap();
        log.append(b"second").unwrap();
        let next = root::take_epoch(&*low).unwrap();
        let add = |kind, rec: &[u8]| low.append(&framed(kind, log.id, next.epoch, rec)).unwrap();
        let left = || {
            let mut out = Vec::new();
            replay(&*low, &|| Ok(next.clone()), &mut |_, r| {
                out.push(r.to_vec());
                Ok(())
            })
            .unwrap();
            out
        };
        add(START, &[]);
        add(COPY, b"second");
        add(END, &2u64.to_le_bytes());
        assert_eq!(left(), [&b"first"[..], b"second"]);
        add(COPY, b"more");
        add(END, &2u64.to_le_bytes());
        assert_eq!(left(), [&b"second"[..], b"more"]);
    }

    /// An opener that comes late to the log drops no frame that the newer
    /// Writer needs.
    #[test]
    fn a_slow_opener_drops_nothing() {
        use lab_facade::{CrashModel, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let low =
            Arc::new(crate::lower::Spaces::new(&world, lab_facade::OpenMode::Writer).unwrap());
        let epoch = || root::take_epoch(&*low).unwrap();
        let open = |head: &HeadValue| Log::open(low.clone(), low.clone(), head);
        open(&epoch()).unwrap().append(b"old").unwrap();
        let (slow, fast) = (epoch(), epoch());
        let log = open(&fast).unwrap();
        log.append(b"new").unwrap();
        let e = open(&slow).err().expect("the slow opener is too late");
        assert_eq!(e.kind, ErrorKind::CasConflict);
        let mut out = Vec::new();
        replay(&*low, &|| Ok(fast.clone()), &mut |_, r| {
            out.push(r.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(out, [b"old", b"new"]);
        log.append(b"more").unwrap();
    }

    /// The record is there when the look at the frames before it fails. So
    /// the caller must not learn that nothing changed.
    #[test]
    fn an_append_with_no_look_is_ambiguous() {
        use lab_facade::{CrashModel, Fault, FaultRule, Space, World, WorldSpec};
        let spec = WorldSpec {
            model: CrashModel::AckDurable,
            payload_on_disk: false,
            seed: 1,
        };
        let world: Arc<dyn World> = lab_world::FaultWorld::new(spec, None, None);
        let low =
            Arc::new(crate::lower::Spaces::new(&world, lab_facade::OpenMode::Writer).unwrap());
        let head = root::take_epoch(&*low).unwrap();
        let log = Log::open(low.clone(), low.clone(), &head).unwrap();
        // So the next append looks at a frame.
        low.append(&framed(RECORD, log.id, log.epoch, b"first"))
            .unwrap();
        let f = world.faults().unwrap();
        let rule = FaultRule {
            space: Space::Log,
            op: "read",
            fault: Fault::Transient,
            skip: 0,
            times: 3,
        };
        f.inject(rule).unwrap();
        let e = log.append(b"second").expect_err("no look");
        assert_eq!(e.kind, ErrorKind::Ambiguous);
        let mut out = Vec::new();
        replay(&*low, &|| Ok(head.clone()), &mut |_, r| {
            out.push(r.to_vec());
            Ok(())
        })
        .unwrap();
        assert_eq!(out, [&b"first"[..], b"second"]);
    }

    #[test]
    fn a_cut_frame_is_no_frame_and_a_wrong_one_is_corrupt() {
        for rec in [&b""[..], b"a", b"a longer record"] {
            let f = framed(RECORD, 3, 4, rec);
            let got = parse(&f).unwrap().unwrap();
            assert_eq!((got.kind, got.log, got.epoch, got.rec), (RECORD, 3, 4, rec));
            for cut in 0..f.len() {
                assert!(parse(&f[..cut]).unwrap().is_none());
            }
            for i in 0..f.len() {
                let mut bad = f.clone();
                bad[i] ^= 0xff;
                assert!(parse(&bad).is_err(), "byte {i}");
            }
        }
    }
}
