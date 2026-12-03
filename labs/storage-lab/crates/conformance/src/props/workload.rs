//! One script that uses every call of a session, for the fault properties. It
//! notes what the candidate promised, so a check can come at any time.

use super::common::{
    Check, LATER, Say, all_there, data, head, head_number, ids, put, record, replay, restart,
    slices, sorted, writer,
};
use crate::Lab;
use lab_facade::{
    CrashModel, ErrorKind, Exec, Fault, FaultRule, Faults, HeadRecord, ObjId, ObjReader, Result,
    Session, Space, StoreError, Verdict, Version, World, exists_all, get_all, put_all, verify_all,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// One call, or a few calls of one kind.
#[derive(Clone, Copy)]
pub enum Do {
    /// Puts these objects.
    Put(&'static [usize]),
    Append,
    Fsync,
    Barrier,
    /// Publishes the next head. It needs these objects.
    Commit(&'static [usize]),
    /// Removes all objects that the next heads do not need.
    Gc,
    /// Reads all that is there, in each way, and checks it.
    Read,
}

/// The objects that the GC removes.
const DEAD: [usize; 2] = [0, 1];
const OBJECTS: usize = 9;

/// The objects 0 and 1 are dead in the GC; 0 is put again after it.
pub const SCRIPT: [Do; 20] = [
    Do::Put(&[0, 1, 2]),
    Do::Append,
    Do::Append,
    Do::Fsync,
    Do::Put(&[3, 4, 5]),
    Do::Commit(&[2, 3, 4, 5]),
    Do::Append,
    Do::Fsync,
    Do::Append,
    Do::Put(&[5, 6, 2, 7]),
    Do::Barrier,
    Do::Read,
    Do::Commit(&[2, 3, 4, 5, 6, 7]),
    Do::Append,
    Do::Gc,
    Do::Read,
    Do::Put(&[0, 8]),
    Do::Commit(&[0, 2, 3, 4, 5, 6, 7, 8]),
    Do::Append,
    Do::Fsync,
];

/// What a commit that was called publishes.
#[derive(Clone)]
struct Head {
    /// The records that it covers.
    covered: usize,
    needs: &'static [usize],
}

/// The work and what is known of it.
pub struct Work {
    objects: Vec<Vec<u8>>,
    /// The objects that a put was called for.
    tried: BTreeSet<usize>,
    /// The objects that must be readable now.
    stored: BTreeSet<usize>,
    /// The objects that must survive a crash.
    durable: BTreeSet<usize>,
    /// The records that an append was called for.
    records: usize,
    /// The records that must survive a crash.
    kept: usize,
    /// The heads that a commit was called for, from number 1 on.
    heads: Vec<Head>,
    /// The last head that a commit gave Ok for.
    acked: usize,
    /// The head that the caller knows to be there, and its version.
    seen: usize,
    version: Option<Version>,
    /// The next step of the script.
    pub at: usize,
    /// At most one read is wrong, so `Bad` is a wrong answer of `verify`.
    pub one_wrong_read: bool,
}

/// Gives the error of a call to the caller, and goes on with its value.
macro_rules! call {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Ok(Err(e)),
        }
    };
}

impl Work {
    /// The sizes of the data depend on the seed.
    pub fn new(seed: u64) -> Self {
        Work {
            objects: (0..OBJECTS as u64)
                .map(|i| data(seed * 100 + i, 150 + (seed * 37 + i * 59) as usize % 400))
                .collect(),
            tried: BTreeSet::new(),
            stored: BTreeSet::new(),
            durable: BTreeSet::new(),
            records: 0,
            kept: 0,
            heads: Vec::new(),
            acked: 0,
            seen: 0,
            version: None,
            at: 0,
            one_wrong_read: false,
        }
    }

    /// The covered records and the objects of head `n`.
    fn head(&self, n: usize) -> (usize, &'static [usize]) {
        match n.checked_sub(1) {
            None => (0, &[]),
            Some(i) => (self.heads[i].covered, self.heads[i].needs),
        }
    }

    fn pick(&self, list: impl IntoIterator<Item = usize>) -> Vec<Vec<u8>> {
        list.into_iter().map(|i| self.objects[i].clone()).collect()
    }

    /// True when the whole script ran.
    pub fn done(&self) -> bool {
        self.at == SCRIPT.len()
    }

    /// Runs the next step. The outer error is a wrong answer, the inner one
    /// is the error of a call. After an error the same step comes again.
    pub fn step(&mut self, s: &dyn Session) -> Check<Result<()>> {
        match SCRIPT[self.at] {
            Do::Put(list) => {
                self.tried.extend(list);
                let items = self.pick(list.iter().copied());
                let mut out = Vec::new();
                call!(put_all(s, &slices(&items), &mut out));
                if out != ids(&items) {
                    return Err("put gave wrong ids".into());
                }
                self.stored.extend(list);
                if s.info().durable_on_return {
                    self.durable.extend(list);
                }
            }
            Do::Append => {
                self.records += 1;
                if let Err(e) = s.log_append(&record(self.records - 1)) {
                    return Ok(Err(e));
                }
            }
            Do::Fsync => {
                call!(s.fsync());
                self.kept = self.records;
            }
            Do::Barrier => {
                call!(s.barrier());
                self.durable = self.stored.clone();
            }
            Do::Commit(needs) => {
                let n = self.seen + 1;
                self.heads.truncate(self.seen);
                self.heads.push(Head {
                    covered: self.records,
                    needs,
                });
                let v = call!(s.commit(self.version.as_ref(), &head(n)));
                self.committed(n, v);
                self.acked = n;
                self.kept = self.records;
                self.durable = self.stored.clone();
            }
            Do::Gc => {
                for i in DEAD {
                    self.stored.remove(&i);
                    self.durable.remove(&i);
                }
                let live: Vec<ObjId> = ids(&self.pick(self.stored.iter().copied()));
                let t = call!(s.gc_begin());
                call!(super::common::feed(s, t, &live));
                call!(s.gc_finish(t, Exec::Auto));
            }
            Do::Read => {
                call!(self.read(s)?);
            }
        }
        self.at += 1;
        Ok(Ok(()))
    }

    fn committed(&mut self, n: usize, v: Version) {
        self.seen = n;
        self.version = Some(v);
    }

    /// Tells that the last append changed nothing.
    pub fn append_failed(&mut self) {
        if matches!(SCRIPT[self.at], Do::Append) {
            self.records -= 1;
        }
    }

    /// What the caller does after Ambiguous: it reads again. A second try of
    /// a commit that worked must not work. After this the step is done, or it
    /// must come again.
    pub fn look_again(&mut self, s: &dyn Session) -> Check {
        match SCRIPT[self.at] {
            Do::Commit(_) => {
                let n = self.seen + 1;
                let (number, v) = head_number(s)?;
                if number == self.seen {
                    return Ok(());
                }
                if number != n {
                    return Err(format!(
                        "after Ambiguous the head is {number}, not the old or the new one"
                    ));
                }
                if s.commit(self.version.as_ref(), &head(n)).is_ok() {
                    return Err("a second try made a second change".into());
                }
                if head_number(s)? != (n, v.clone()) {
                    return Err("a second try changed the head".into());
                }
                self.committed(n, v.ok_or("the head has no version")?);
                self.at += 1;
            }
            Do::Append => {
                let (covered, _) = self.head(self.seen);
                if covered + replay(s)?.len() == self.records {
                    self.at += 1;
                } else {
                    self.records -= 1;
                }
            }
            // The same call again does no harm.
            _ => {}
        }
        Ok(())
    }

    /// A call of the commit step that gave an error other than Ambiguous
    /// changed nothing.
    pub fn commit_changed_nothing(&self, s: &dyn Session, e: &StoreError) -> Check {
        if matches!(SCRIPT[self.at], Do::Commit(_)) && head_number(s)?.0 != self.seen {
            return Err(format!("commit gave {e}, but the head changed"));
        }
        Ok(())
    }

    /// Reads all in each way, in the session that did the work.
    pub fn read(&self, s: &dyn Session) -> Check<Result<()>> {
        let all = ids(&self.objects);
        for via in [Exec::Host, Exec::Auto] {
            let mut bad = None;
            call!(get_all(s, &all, via, &mut |i, d| {
                match d {
                    Some(d) if d != self.objects[i].as_slice() => {
                        bad.get_or_insert(format!("object {i} has wrong bytes"));
                    }
                    None if self.stored.contains(&i) => {
                        bad.get_or_insert(format!("object {i} is missing"));
                    }
                    Some(_) if !self.tried.contains(&i) => {
                        bad.get_or_insert(format!("object {i} was never put"));
                    }
                    _ => {}
                }
                Ok(())
            }));
            if let Some(bad) = bad {
                return Err(bad);
            }
        }
        let mut there = Vec::new();
        call!(exists_all(s, &all, Exec::Auto, &mut there));
        let mut verdicts = Vec::new();
        call!(verify_all(s, &all, Exec::Auto, &mut verdicts));
        if self.stored.iter().any(|i| verdicts[*i] == Verdict::Bad) {
            if self.one_wrong_read {
                return Err("verify says Bad for a good object after one wrong read".into());
            }
            // With a fault in the read this is a right answer.
            return Ok(Err(StoreError::new(ErrorKind::Corrupt, "verify says Bad")));
        }
        for i in &self.stored {
            if !there[*i] || verdicts[*i] != Verdict::Good {
                return Err(format!(
                    "object {i}: exists says {}, verify says {:?}",
                    there[*i], verdicts[*i]
                ));
            }
        }
        let mut listed = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let page = call!(s.scan(after.as_deref(), 4));
            listed.extend(page.items);
            match page.next {
                Some(t) => after = Some(t),
                None => break,
            }
        }
        if let Some(i) = self.stored.iter().find(|i| !listed.contains(&all[**i])) {
            return Err(format!("scan does not give object {i}"));
        }
        let now: Option<(HeadRecord, Version)> = call!(s.head());
        let want = self.version.clone().map(|v| (head(self.seen), v));
        if now != want {
            return Err("head gave a wrong head".into());
        }
        let mut got = Vec::new();
        call!(s.replay(&mut |_, r| {
            got.push(r.to_vec());
            Ok(())
        }));
        let (covered, _) = self.head(self.seen);
        let want: Vec<Vec<u8>> = (covered..self.records).map(record).collect();
        if got != want {
            return Err(format!(
                "replay gave {} records, not the right {}",
                got.len(),
                want.len()
            ));
        }
        for i in self.stored.iter().take(2) {
            let r: Option<Box<dyn ObjReader>> = call!(s.open_reader(&all[*i]));
            let Some(mut r) = r else {
                return Err(format!("open_reader does not find object {i}"));
            };
            let mut buf = vec![0; 60];
            call!(r.read_at(20, &mut buf));
            if buf != self.objects[*i][20..80] {
                return Err(format!("a reader gave wrong bytes of object {i}"));
            }
        }
        Ok(Ok(()))
    }

    /// The session can have stopped after a failed sync. A read works, or it
    /// gives Io, but it never loses an object and never gives wrong bytes.
    pub fn reads_lose_nothing(&self, s: &dyn Session) -> Check {
        for i in &self.stored {
            let mut got = None;
            let read = s.get(&[ObjId::of(&self.objects[*i])], Exec::Host, &mut |_, d| {
                got = d.map(<[u8]>::to_vec);
                Ok(())
            });
            match read {
                Err(e) if e.kind == ErrorKind::Io => {}
                Err(e) => return Err(format!("after a failed sync: get gave {e}")),
                Ok(()) if got.as_ref() == Some(&self.objects[*i]) => {}
                Ok(()) => {
                    return Err(format!(
                        "after a failed sync: object {i} is gone or wrong in the session"
                    ));
                }
            }
        }
        Ok(())
    }

    /// Checks the store after a crash. Every session was dropped.
    pub fn after_crash(&self, lab: &Lab, world: &Arc<dyn World>) -> Check<Arc<dyn Session>> {
        let s = writer(lab, world)?;
        let (n, _) = head_number(&*s)?;
        if !(self.acked..=self.heads.len()).contains(&n) {
            return Err(format!(
                "after the crash the head is {n}; commit {} gave Ok and commit {} was called",
                self.acked,
                self.heads.len()
            ));
        }
        let (covered, needs) = self.head(n);
        let tried: Vec<usize> = self.tried.iter().copied().collect();
        let wanted = ids(&self.pick(tried.iter().copied()));
        let got = super::common::get(&*s, &wanted, Exec::Host)?;
        for (k, i) in tried.iter().enumerate() {
            match &got[k] {
                Some(d) if *d != self.objects[*i] => {
                    return Err(format!("after the crash object {i} has wrong bytes"));
                }
                None if needs.contains(i) => {
                    return Err(format!("head {n} needs object {i}, which is lost"));
                }
                None if self.durable.contains(i) => {
                    return Err(format!("object {i} is lost, but it was durable"));
                }
                _ => {}
            }
        }
        // Every call must say the same of an object.
        let there: Vec<bool> = got.iter().map(Option::is_some).collect();
        let mut says = Vec::new();
        exists_all(&*s, &wanted, Exec::Host, &mut says).say("exists")?;
        if says != there {
            return Err("after the crash exists and get do not agree".into());
        }
        let mut verdicts = Vec::new();
        verify_all(&*s, &wanted, Exec::Host, &mut verdicts).say("verify")?;
        let good = |t: &bool| if *t { Verdict::Good } else { Verdict::Missing };
        if verdicts != there.iter().map(good).collect::<Vec<_>>() {
            return Err("after the crash verify and get do not agree".into());
        }
        let listed = super::common::scan(&*s, 5)?;
        let found = wanted.iter().zip(&there).filter(|(_, t)| **t);
        if sorted(listed) != sorted(found.map(|(id, _)| *id).collect()) {
            return Err("after the crash scan and get do not agree".into());
        }
        let got = replay(&*s)?;
        let want: Vec<Vec<u8>> = (covered..self.records).map(record).collect();
        if !want.starts_with(&got) {
            return Err(format!(
                "after the crash the replay after head {n} has a wrong record, a gap or another order"
            ));
        }
        if covered + got.len() < self.kept {
            return Err(format!(
                "{} records are there, but fsync or commit kept {}",
                covered + got.len(),
                self.kept
            ));
        }
        Ok(s)
    }

    /// The store goes on after a crash: a put of each object, and a record,
    /// survive the next crash.
    pub fn goes_on(&self, lab: &Lab, world: &Arc<dyn World>, s: Arc<dyn Session>) -> Check {
        let mut records = replay(&*s)?;
        put(&*s, &self.objects)?;
        s.barrier().say("barrier")?;
        s.log_append(&record(LATER)).say("log_append")?;
        records.push(record(LATER));
        s.fsync().say("fsync")?;
        drop(s);
        let s = restart(lab, world)?;
        all_there(&*s, &self.objects, "put again after the crash")?;
        if replay(&*s)? != records {
            return Err("a record after the crash, and its fsync, did not work".into());
        }
        Ok(())
    }
}

/// A call that a fault can change, and how often a clean run makes it.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub space: Space,
    pub op: &'static str,
    pub count: u64,
}

impl Target {
    pub fn rule(self, fault: Fault, skip: u64, times: u32) -> FaultRule {
        FaultRule {
            space: self.space,
            op: self.op,
            fault,
            skip: skip as u32,
            times,
        }
    }

    /// The calls to change: the first ones, then some of the others.
    pub fn skips(self, full: bool) -> Vec<u64> {
        let step = if full { 1 } else { (self.count / 6).max(1) };
        (0..self.count)
            .filter(|k| *k < 6 || k.is_multiple_of(step))
            .collect()
    }
}

/// The calls of a clean run that can have this fault.
pub fn targets(lab: &Lab, model: CrashModel, fault: Fault) -> Check<Vec<Target>> {
    let world = lab.new_world(model);
    let s = writer(lab, &world)?;
    let mut work = Work::new(1);
    while !work.done() {
        work.step(&*s)?.say("a run with no fault")?;
    }
    drop(s);
    work.after_crash(lab, &world)?;
    Ok(targets_of(faults(&world)?, fault))
}

/// The calls that this world saw and that can have this fault.
pub fn targets_of(f: &dyn Faults, fault: Fault) -> Vec<Target> {
    f.ops_seen()
        .into_iter()
        .map(|(space, op, count)| Target { space, op, count })
        .filter(|t| f.inject(t.rule(fault, 0, 0)).is_ok())
        .collect()
}

pub fn faults(world: &Arc<dyn World>) -> Check<&dyn Faults> {
    world.faults().ok_or_else(|| "no fault switches".into())
}
