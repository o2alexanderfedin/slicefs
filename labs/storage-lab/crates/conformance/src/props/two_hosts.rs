//! Two hosts share the blobs and the refs. Each has its own log and its own
//! local space. The store moves from one host to the other one, with no host
//! that is lost.
//!
//! A host that cannot open, because its log has records that a head of another
//! host does not know, is a weakness and no Fail. Then it must say so each
//! time, and it must not lose the records.

use super::common::{
    Cases, Check, Say, all_gone, all_there, gc, head_number, ids, next_head, objects, put, record,
    replay, weakness, writer,
};
use crate::gate::View;
use crate::{ACK, Backend, Lab, Outcome, Property};
use lab_facade::{
    CrashModel, ErrorKind, Exec, OpenMode, Result, SeededSource, Session, World, put_all,
};
use std::sync::Arc;

pub(crate) const PROPERTY: Property = Property {
    name: "two_hosts",
    rule: "A host never deletes, replays or trusts the log position of the log of another host; an older writer on another host changes nothing; what a host keeps for itself is not trusted after another host changed the store",
    backends: &[Backend::FaultWorld, Backend::S3],
    models: ACK,
    run,
};

const N: usize = 6;
const LEN: usize = 600;

/// A store that two hosts share.
struct Hosts<'a> {
    lab: &'a Lab,
    shared: Arc<dyn World>,
    own: [Arc<dyn World>; 2],
}

impl<'a> Hosts<'a> {
    fn new(lab: &'a Lab, model: CrashModel) -> Self {
        Hosts {
            lab,
            shared: lab.new_world(model),
            own: [lab.new_world(model), lab.new_world(model)],
        }
    }

    fn world(&self, host: usize) -> Arc<dyn World> {
        View::of_host(&self.shared, &self.own[host]).world()
    }

    fn open(&self, host: usize) -> Check<Arc<dyn Session>> {
        writer(self.lab, &self.world(host)).map_err(|e| format!("host {host}: {e}"))
    }
}

fn append(s: &dyn Session, numbers: std::ops::Range<usize>) -> Check {
    for n in numbers {
        s.log_append(&record(n)).say("log_append")?;
    }
    s.fsync().say("fsync")
}

fn records(numbers: std::ops::Range<usize>) -> Vec<Vec<u8>> {
    numbers.map(record).collect()
}

/// Records that were synced on host 0 and that no head covers, while host 1
/// appends `other` records and commits.
fn log_moves(
    lab: &Lab,
    model: CrashModel,
    covered: usize,
    other: usize,
    crash: bool,
) -> Check<bool> {
    let h = Hosts::new(lab, model);
    let s = h.open(0)?;
    append(&*s, 0..covered)?;
    if covered > 0 {
        next_head(&*s, 1)?;
    }
    append(&*s, covered..covered + 4)?;
    drop(s);
    let s = h.open(1)?;
    if !replay(&*s)?.is_empty() {
        return Err("host 1 replays records of host 0".into());
    }
    append(&*s, 100..100 + other)?;
    if replay(&*s)? != records(100..100 + other) {
        return Err("host 1 does not replay its own records".into());
    }
    next_head(&*s, 2)?;
    if !replay(&*s)?.is_empty() {
        return Err("host 1 replays its covered records".into());
    }
    drop(s);
    if crash {
        h.own[0].crash();
    }
    let want = records(covered..covered + 4);
    match lab.candidate.open(&h.world(0), OpenMode::Writer) {
        Ok(s) => {
            let got = replay(&*s)?;
            if got != want {
                return Err(format!(
                    "host 0 replays {} records, but {} were synced and no head covers them",
                    got.len(),
                    want.len()
                ));
            }
            // Its own commit covers its own records, and host 1 has none.
            next_head(&*s, 3)?;
            if !replay(&*s)?.is_empty() {
                return Err("host 0 replays its covered records".into());
            }
            append(&*s, 200..202)?;
            drop(s);
            if !replay(&*h.open(1)?)?.is_empty() {
                return Err("host 1 replays a record that is not its own".into());
            }
            if replay(&*h.open(0)?)? != records(200..202) {
                return Err("host 0 lost its last records".into());
            }
        }
        Err(e) => {
            weakness(PROPERTY.name, &format!("host 0 does not open: {e}"));
            // The same answer again: the records are still there.
            if h.open(0).is_ok() {
                return Err("the second open of host 0 forgets the records".into());
            }
        }
    }
    Ok(true)
}

/// A writer on host 0 that is older than the one on host 1.
fn old_writer(lab: &Lab, model: CrashModel, commits: bool) -> Check<bool> {
    let h = Hosts::new(lab, model);
    let [live, dead] = [1, 2].map(|k| objects(k, N, LEN));
    let old = h.open(0)?;
    put(&*old, &live)?;
    put(&*old, &dead)?;
    next_head(&*old, 1)?;
    append(&*old, 0..2)?;
    let t = old.gc_begin().say("gc_begin")?;
    let new = h.open(1)?;
    if new.epoch() <= old.epoch() {
        return Err("the epoch did not grow".into());
    }
    if commits {
        append(&*new, 100..103)?;
        next_head(&*new, 2)?;
    }
    let version = new.head().say("head")?.map(|(_, v)| v);
    let before = head_number(&*new)?;
    let mut out = Vec::new();
    let mut calls: Vec<(&str, Result<()>)> = vec![
        ("log_append", old.log_append(b"never").map(drop)),
        ("a second log_append", old.log_append(b"never").map(drop)),
        ("put", old.put(&[b"never"], &mut out)),
        ("a put that is there", old.put(&[&live[0]], &mut out)),
        (
            "write_stream",
            old.write_stream(&mut SeededSource::new(1, 70_000))
                .map(drop),
        ),
        ("gc_feed", old.gc_feed(t, &[])),
        ("gc_finish", old.gc_finish(t, Exec::Auto).map(drop)),
        ("gc_begin", old.gc_begin().map(drop)),
    ];
    let never = old
        .commit(version.as_ref(), &super::common::head(99))
        .map(drop);
    calls.push(("commit", never));
    let mut wrong = Vec::new();
    for (name, got) in calls {
        match got {
            Err(e) if e.kind == ErrorKind::CasConflict => {}
            Err(e) => wrong.push(format!("{name} of the old writer on host 0 gave {e}")),
            Ok(()) => wrong.push(format!("{name} of the old writer on host 0 worked")),
        }
    }
    // It is no changing call.
    let _ = old.fsync();
    drop(old);
    if head_number(&*new)? != before {
        wrong.push("the head changed".into());
    }
    if let Err(e) = all_there(&*new, &live, "live") {
        wrong.push(e);
    }
    if let Err(e) = all_there(&*new, &dead, "not collected by the new writer") {
        wrong.push(e);
    }
    drop(new);
    let got = replay(&*h.open(0)?)?;
    if got != records(0..2) {
        wrong.push(format!(
            "then host 0 replays {} records, not its 2 synced ones",
            got.len()
        ));
    }
    match wrong.is_empty() {
        true => Ok(true),
        false => Err(wrong.join(", ")),
    }
}

/// Host 1 removes and moves objects. Host 0 comes back with its own local
/// space, which is old now.
fn stale_local(lab: &Lab, model: CrashModel, put_again: bool) -> Check<bool> {
    let h = Hosts::new(lab, model);
    let [live, gone, more] = [1, 2, 3].map(|k| objects(k, N, LEN));
    let s = h.open(0)?;
    for (a, b) in live.chunks(1).zip(gone.chunks(1)) {
        put(&*s, a)?;
        put(&*s, b)?;
    }
    next_head(&*s, 1)?;
    // A GC with nothing to remove, so that all caches of the host are there.
    gc(&*s, &[ids(&live), ids(&gone)].concat())?;
    next_head(&*s, 2)?;
    s.close().say("close")?;
    drop(s);
    let s = h.open(1)?;
    put(&*s, &more)?;
    next_head(&*s, 3)?;
    let keep = [ids(&live), ids(&more)].concat();
    super::common::all_go_after_gcs(&*s, &keep, &gone, "removed by host 1")?;
    next_head(&*s, 4)?;
    s.close().say("close")?;
    drop(s);
    let s = h.open(0)?;
    if head_number(&*s)?.0 != 4 {
        return Err("host 0 does not see the head of host 1".into());
    }
    all_there(&*s, &live, "host 0: live object")?;
    all_there(&*s, &more, "host 0: object of host 1")?;
    if !put_again {
        all_gone(&*s, &gone, "host 0: removed by host 1")?;
    }
    let mut out = Vec::new();
    let slices: Vec<&[u8]> = gone.iter().map(Vec::as_slice).collect();
    put_all(&*s, &slices, &mut out).say("put")?;
    all_there(&*s, &gone, "host 0: put again")?;
    next_head(&*s, 5)?;
    drop(s);
    h.own[0].crash();
    h.own[1].crash();
    h.shared.crash();
    for host in [1, 0] {
        let s = h.open(host)?;
        for (set, what) in [(&live, "live"), (&more, "more"), (&gone, "put again")] {
            all_there(&*s, set, &format!("host {host}, after a crash: {what}"))?;
        }
    }
    Ok(true)
}

fn run(lab: &Lab, model: CrashModel) -> Outcome {
    let mut cases = Cases::default();
    for crash in [false, true] {
        for (covered, other) in [(0, 2), (0, 20), (5, 1), (5, 20)] {
            cases.add(
                &format!("log moves, {covered} covered, {other} on host 1, crash {crash}"),
                log_moves(lab, model, covered, other, crash),
            );
        }
    }
    for commits in [false, true] {
        cases.add(
            &format!("old writer, new one commits {commits}"),
            old_writer(lab, model, commits),
        );
    }
    for put_again in [false, true] {
        cases.add(
            &format!("stale local space, put at once {put_again}"),
            stale_local(lab, model, put_again),
        );
    }
    cases.outcome()
}
