//! What the properties share.

use crate::{Lab, Outcome};
use lab_facade::{
    CrashModel, ErrorKind, Exec, GcTicket, HeadRecord, Lsn, ObjId, OpenMode, Result, Rng, Session,
    StoreError, Verdict, Version, World, exists_all, get_all, put_all, verify_all,
};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// The result of a check. The text says what is wrong.
pub type Check<T = ()> = std::result::Result<T, String>;

/// The most pages of one listing. A listing that gives more has no end.
const MAX_PAGES: usize = 10_000;

/// Turns an error of a call into a text.
pub trait Say<T> {
    /// `what` is the call.
    fn say(self, what: &str) -> Check<T>;
}

impl<T> Say<T> for Result<T> {
    fn say(self, what: &str) -> Check<T> {
        self.map_err(|e| format!("{what}: {e}"))
    }
}

pub fn outcome(r: Check) -> Outcome {
    match r {
        Ok(()) => Outcome::Pass,
        Err(why) => Outcome::Fail(why),
    }
}

/// The outcome when a property can also not run, with the reason.
pub fn outcome_or_not_run(r: Check<Option<String>>) -> Outcome {
    match r {
        Ok(None) => Outcome::Pass,
        Ok(Some(why)) => Outcome::NotRun(why),
        Err(why) => Outcome::Fail(why),
    }
}

/// The number of a record after a crash.
pub const LATER: usize = 1000;

/// An error that a script makes when a call gives a wrong answer.
pub fn wrong<T>(op: &'static str, what: &'static str) -> Result<T> {
    Err(StoreError::with(ErrorKind::Io, op, what))
}

/// Random bytes, so a design that compresses saves nothing.
pub fn data(seed: u64, len: usize) -> Vec<u8> {
    let mut d = vec![0; len];
    Rng::new(seed).fill(&mut d);
    d
}

/// `n` objects that differ, of `len` bytes or a little more.
pub fn objects(seed: u64, n: usize, len: usize) -> Vec<Vec<u8>> {
    (0..n)
        .map(|i| data(seed * 10_000 + i as u64, len + i))
        .collect()
}

pub fn ids(objects: &[Vec<u8>]) -> Vec<ObjId> {
    objects.iter().map(|d| ObjId::of(d)).collect()
}

pub fn sorted(mut ids: Vec<ObjId>) -> Vec<ObjId> {
    ids.sort();
    ids
}

pub fn slices(objects: &[Vec<u8>]) -> Vec<&[u8]> {
    objects.iter().map(Vec::as_slice).collect()
}

pub fn writer(lab: &Lab, world: &Arc<dyn World>) -> Check<Arc<dyn Session>> {
    lab.candidate
        .open(world, OpenMode::Writer)
        .say("open as Writer")
}

/// A crash and a new Writer. To play the end of the process, the caller drops
/// its sessions first.
pub fn restart(lab: &Lab, world: &Arc<dyn World>) -> Check<Arc<dyn Session>> {
    world.crash();
    writer(lab, world)
}

/// Puts objects and checks the ids.
pub fn put(s: &dyn Session, objects: &[Vec<u8>]) -> Check {
    let mut out = Vec::new();
    put_all(s, &slices(objects), &mut out).say("put")?;
    if out != ids(objects) {
        return Err("put gave wrong ids".into());
    }
    Ok(())
}

/// Collects what `get` gives and checks that each index comes once.
pub struct Got {
    items: Vec<Option<Vec<u8>>>,
    times: Vec<u32>,
}

impl Got {
    pub fn new(n: usize) -> Self {
        Got {
            items: vec![None; n],
            times: vec![0; n],
        }
    }

    pub fn add(&mut self, i: usize, d: Option<&[u8]>) -> Result<()> {
        let Some(n) = self.times.get_mut(i) else {
            return wrong("get", "an index that was not asked for");
        };
        *n += 1;
        self.items[i] = d.map(<[u8]>::to_vec);
        Ok(())
    }

    pub fn done(self) -> Check<Vec<Option<Vec<u8>>>> {
        match self.times.iter().position(|n| *n != 1) {
            Some(i) => Err(format!("get gave index {i} {} times", self.times[i])),
            None => Ok(self.items),
        }
    }
}

/// Reads objects.
pub fn get(s: &dyn Session, ids: &[ObjId], via: Exec) -> Check<Vec<Option<Vec<u8>>>> {
    let mut got = Got::new(ids.len());
    get_all(s, ids, via, &mut |i, d| got.add(i, d)).say("get")?;
    got.done()
}

/// Every object must be there with its bytes, by each call that looks.
pub fn all_there(s: &dyn Session, objects: &[Vec<u8>], what: &str) -> Check {
    let ids = ids(objects);
    // `exists` and `verify` come first, because `get` can pin an object.
    let mut there = Vec::new();
    exists_all(s, &ids, Exec::Auto, &mut there).say("exists")?;
    if let Some(i) = there.iter().position(|t| !t) {
        return Err(format!("{what}: object {i} is missing"));
    }
    let mut good = Vec::new();
    verify_all(s, &ids, Exec::Auto, &mut good).say("verify")?;
    if let Some(i) = good.iter().position(|v| *v != Verdict::Good) {
        return Err(format!("{what}: verify says {:?} for object {i}", good[i]));
    }
    if there.len() != ids.len() || good.len() != ids.len() {
        return Err(format!("{what}: exists or verify gave too few answers"));
    }
    for via in [Exec::Host, Exec::Auto] {
        for (i, (got, want)) in get(s, &ids, via)?.iter().zip(objects).enumerate() {
            match got {
                Some(d) if d == want => {}
                Some(_) => return Err(format!("{what}: object {i} has wrong bytes")),
                None => return Err(format!("{what}: object {i} is missing in get")),
            }
        }
    }
    Ok(())
}

/// No object may be there.
pub fn all_gone(s: &dyn Session, objects: &[Vec<u8>], what: &str) -> Check {
    let ids = ids(objects);
    let mut there = Vec::new();
    exists_all(s, &ids, Exec::Auto, &mut there).say("exists")?;
    if there != vec![false; ids.len()] {
        return Err(format!("{what}: exists still says true for an object"));
    }
    if get(s, &ids, Exec::Auto)?.iter().any(Option::is_some) {
        return Err(format!("{what}: get still gives an object"));
    }
    let all = scan(s, 100)?;
    if ids.iter().any(|id| all.contains(id)) {
        return Err(format!("{what}: scan still gives an object"));
    }
    Ok(())
}

/// The most whole GCs that a dead object may stay for.
pub const GRACE: usize = 3;

/// Runs GCs until the objects are gone. `live` is the live set of each.
/// The first GC is done by the caller already.
pub fn all_go(s: &dyn Session, live: &[ObjId], objects: &[Vec<u8>], what: &str) -> Check {
    for _ in 1..GRACE {
        if all_gone(s, objects, what).is_ok() {
            return Ok(());
        }
        gc(s, live)?;
    }
    all_gone(s, objects, what)
}

/// The same, with the first GC.
pub fn all_go_after_gcs(s: &dyn Session, live: &[ObjId], objects: &[Vec<u8>], what: &str) -> Check {
    gc(s, live)?;
    all_go(s, live, objects, what)
}

/// Prints a weakness: the rule permits it, but a person must know it. Each
/// line comes once in a process.
pub fn weakness(property: &str, text: &str) {
    static SEEN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let line = format!("WEAKNESS {property}: {text}");
    if SEEN.lock().unwrap().insert(line.clone()) {
        println!("{line}");
    }
}

/// Publishes the next head. It ends the pins of the puts so far.
pub fn next_head(s: &dyn Session, number: usize) -> Check<Version> {
    let version = s.head().say("head")?.map(|(_, v)| v);
    s.commit(version.as_ref(), &head(number)).say("commit")
}

/// Runs each case and collects what fails, so that one bug does not hide
/// another one. A case that did not run makes the property a NotRun.
#[derive(Default)]
pub struct Cases {
    failed: Vec<String>,
    not_run: Vec<String>,
    ran: usize,
}

impl Cases {
    /// `ran` is false when the order that the case needs never came.
    pub fn add(&mut self, name: &str, r: Check<bool>) {
        // For a person who looks at a run.
        if std::env::var_os("LAB_CASES").is_some() {
            println!("CASE [{name}] {r:?}");
        }
        match r {
            Ok(true) => self.ran += 1,
            Ok(false) => self.not_run.push(name.into()),
            Err(why) => self.failed.push(format!("[{name}] {why}")),
        }
    }

    /// The same for a case that can be without meaning for a design. Then it
    /// is `None` and does not count in any way.
    pub fn add_some(&mut self, name: &str, r: Check<Option<bool>>) {
        if let Some(r) = r.transpose() {
            self.add(name, r);
        }
    }

    pub fn outcome(self) -> Outcome {
        if !self.failed.is_empty() {
            let mut text = self.failed.join("; ");
            if !self.not_run.is_empty() {
                text += &format!("; did not run: {}", self.not_run.join(", "));
            }
            return Outcome::Fail(text);
        }
        if self.ran == 0 || !self.not_run.is_empty() {
            return Outcome::NotRun(format!("no stop came in {:?}", self.not_run));
        }
        Outcome::Pass
    }
}

/// The different failures of the runs of one case. A wrong answer of one run
/// must not hide a loss in another one.
#[derive(Default)]
pub struct Failures {
    texts: Vec<String>,
    kinds: BTreeSet<String>,
}

impl Failures {
    /// The most texts of one case.
    const MOST: usize = 6;

    /// Two texts that differ only in numbers are one kind. The part before the
    /// first colon says which run it was.
    pub fn add(&mut self, run: &str, why: String) {
        for why in why.split(" // ") {
            let kind = why.chars().filter(|c| !c.is_ascii_digit()).collect();
            if self.kinds.insert(kind) && self.texts.len() < Self::MOST {
                self.texts.push(format!("{run}: {why}"));
            }
        }
    }

    pub fn done<T>(self, value: T) -> Check<T> {
        match self.texts.is_empty() {
            true => Ok(value),
            false => Err(self.texts.join(" // ")),
        }
    }
}

/// The ids of all pages, in the order of the pages.
pub fn scan(s: &dyn Session, limit: usize) -> Check<Vec<ObjId>> {
    let mut out = Vec::new();
    let mut after = None;
    for _ in 0..MAX_PAGES {
        let page = s.scan(after.as_deref(), limit).say("scan")?;
        if page.items.len() > limit {
            return Err(format!("a page of {limit} has {} ids", page.items.len()));
        }
        out.extend(page.items);
        match page.next {
            Some(t) => after = Some(t),
            None => return Ok(out),
        }
    }
    Err(format!("scan gave more than {MAX_PAGES} pages"))
}

/// The records that no commit covers.
pub fn replay(s: &dyn Session) -> Check<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut last: Option<Lsn> = None;
    let mut up = true;
    s.replay(&mut |l, rec| {
        up &= last.is_none_or(|b| b < l);
        last = Some(l);
        out.push(rec.to_vec());
        Ok(())
    })
    .say("replay")?;
    if !up {
        return Err("the positions of the replay do not go up".into());
    }
    Ok(out)
}

/// A record that names its number.
pub fn record(number: usize) -> Vec<u8> {
    let mut r = (number as u64).to_le_bytes().to_vec();
    r.extend(data(7_000 + number as u64, number * 37 % 3000));
    r
}

/// A head that names its number, from 1 on.
pub fn head(number: usize) -> HeadRecord {
    HeadRecord {
        number: number as u64,
        root: None,
        payload: data(8_000 + number as u64, 20),
    }
}

/// The number and the version of the published head, or 0 and `None`. It must
/// be a head that [`head`] made.
pub fn head_number(s: &dyn Session) -> Check<(usize, Option<Version>)> {
    let Some((h, v)) = s.head().say("head")? else {
        return Ok((0, None));
    };
    let number = h.number as usize;
    if h != head(number) {
        return Err(format!("the head {number} is not the one of its commit"));
    }
    Ok((number, Some(v)))
}

/// Feeds a live set. The parts are small, so that a few objects give more
/// than one.
pub fn feed(s: &dyn Session, t: GcTicket, live: &[ObjId]) -> Result<()> {
    let part = s.info().max_batch_items.clamp(1, 7);
    for part in sorted(live.to_vec()).chunks(part) {
        s.gc_feed(t, part)?;
    }
    Ok(())
}

/// A whole GC.
pub fn gc(s: &dyn Session, live: &[ObjId]) -> Check {
    let t = s.gc_begin().say("gc_begin")?;
    feed(s, t, live).say("gc_feed")?;
    s.gc_finish(t, Exec::Auto).say("gc_finish")?;
    Ok(())
}

/// Calls made by the script before a crash.
pub type ScriptRun<'a, D> = dyn Fn(&dyn Session, usize, &mut D) -> Result<()> + 'a;

/// A script of calls that a crash stops.
pub struct Script<'a, D> {
    /// The number of calls.
    pub calls: usize,
    /// False: on real storage the crash comes only after the last call.
    pub between: bool,
    /// Runs the first calls on a new session and stops at the first error.
    /// It notes in `D` what it got done.
    pub run: &'a ScriptRun<'a, D>,
    /// Checks the store after the crash. Every session was dropped.
    pub check: &'a dyn Fn(&Arc<dyn World>, &D) -> Check,
}

impl<D: Default> Script<'_, D> {
    /// Crashes the script between its calls, and in a fault world at each
    /// step too.
    pub fn crash_everywhere(&self, lab: &Lab, model: CrashModel) -> Check {
        let real = lab.new_world(model).faults().is_none();
        let first = if real && !self.between { self.calls } else { 0 };
        let mut steps = 0;
        for calls in first..=self.calls {
            steps = self
                .one(lab, model, None, calls)
                .map_err(|e| format!("crash at the end of call {calls}: {e}"))?;
        }
        if real {
            return Ok(());
        }
        if steps < 2 {
            return Err(format!("the run had only {steps} steps"));
        }
        for n in 0..steps {
            let at = |e| format!("crash at step {n} of {steps}: {e}");
            let got = self.one(lab, model, Some(n), self.calls).map_err(at)?;
            if got != n {
                let e = format!("the crash did not come; {got} steps were done");
                return Err(at(e));
            }
        }
        Ok(())
    }

    /// One run on a new world. Gives the steps before the crash.
    fn one(&self, lab: &Lab, model: CrashModel, step: Option<u64>, calls: usize) -> Check<u64> {
        let world = lab.new_world(model);
        if let (Some(f), Some(_)) = (world.faults(), step) {
            f.crash_at_step(step);
        }
        let mut done = D::default();
        let ran = lab
            .candidate
            .open(&world, OpenMode::Writer)
            .and_then(|s| (self.run)(&*s, calls, &mut done));
        // A crash inside can show as any error of the candidate.
        if step.is_none() {
            ran.say("a run with no crash inside")?;
        }
        let steps = world.faults().map_or(0, |f| f.steps());
        world.crash();
        (self.check)(&world, &done)?;
        Ok(steps)
    }
}
