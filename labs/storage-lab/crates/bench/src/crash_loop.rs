//! W5: the crash loop.
//!
//! A round runs a script of calls, crashes in the middle, opens the store
//! again and checks it. The script and all of its bytes come from the seed
//! and the number of the round. So the checks need only to know how many
//! calls of the script returned.
//!
//! On a world with a crash switch, the crash is at a seeded step. On real
//! storage a child process runs the script, and the driver kills it at a
//! seeded time. The child prints one line for each acknowledged commit and
//! fsync.
//!
//! A kill of a process loses no bytes that the system holds. So only the
//! fault world tests that a sync was made.

use crate::measure::{Cost, Mark, median};
use crate::report::Metric;
use crate::scratch::ID;
use crate::workloads::MakeWorld;
use crate::{Failure, Run, io};
use lab_facade::{
    Candidate, ErrorKind, Exec, Faults, HeadRecord, ObjId, OpenMode, Result, Rng, SeededSource,
    Session, Source, StoreError, Version, World, get_all, names, put_all,
};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The calls of one script.
const CALLS: u64 = 400;
/// A crash is at one of this many steps.
const STEPS: u64 = 250;
/// The most objects of one put.
const OBJECTS: u64 = 4;
/// The most bytes of one object.
const OBJECT_BYTES: u64 = 8 << 10;
/// The most bytes of one log record.
const RECORD_BYTES: u64 = 512;
/// The most objects of one root.
const ROOT_OBJECTS: usize = 128;
/// How many roots before the head a check reads.
const ROOTS_BACK: usize = 8;
/// The ids of one page of the scan.
const PAGE: usize = 256;
/// More output than this is not of the script.
const OUTPUT: u64 = 1 << 20;

/// One call of a script. A number names the bytes of an object or a record
/// and comes only once in all rounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// Puts objects.
    Put {
        /// The number of the first one.
        first: u64,
        /// How many.
        count: u64,
    },
    /// Adds a log record.
    Append(u64),
    /// Makes the log durable.
    Fsync,
    /// Makes the objects durable.
    Barrier,
    /// Publishes a head with the objects since the last one.
    Commit,
}

impl Call {
    /// The word of the line that a child prints.
    fn word(&self) -> Option<&'static str> {
        match self {
            Call::Fsync => Some("fsync"),
            Call::Commit => Some("commit"),
            _ => None,
        }
    }
}

/// The choices of one round. `what` makes them differ.
fn choices(seed: u64, round: u64, what: u64) -> Rng {
    Rng::new(seed ^ (round + 1).rotate_left(40) ^ what.rotate_left(60))
}

/// The calls of a round.
pub fn script(seed: u64, round: u64) -> Vec<Call> {
    let mut rng = choices(seed, round, 1);
    let mut next = (round + 1) << 32;
    let mut number = |n: u64| {
        let first = next;
        next += n;
        first
    };
    (0..CALLS)
        .map(|_| match rng.below(100) {
            0..35 => {
                let count = 1 + rng.below(OBJECTS);
                Call::Put {
                    first: number(count),
                    count,
                }
            }
            35..70 => Call::Append(number(1)),
            70..82 => Call::Fsync,
            82..85 => Call::Barrier,
            _ => Call::Commit,
        })
        .collect()
}

/// The bytes with this number.
fn bytes(seed: u64, number: u64, most: u64) -> Result<Vec<u8>> {
    let mut src = SeededSource::new(seed ^ number, most);
    let mut len = [0; 8];
    src.read_at(0, &mut len)?;
    let mut data = vec![0; (8 + u64::from_le_bytes(len) % (most - 7)) as usize];
    src.read_at(0, &mut data)?;
    data[..8].copy_from_slice(&number.to_le_bytes());
    Ok(data)
}

fn objects(seed: u64, first: u64, count: u64) -> Result<Vec<Vec<u8>>> {
    (first..first + count)
        .map(|n| bytes(seed, n, OBJECT_BYTES))
        .collect()
}

/// The bytes of a root: the root before it (zeros in the first one), then
/// the objects.
fn root_bytes(before: Option<ObjId>, ids: &[ObjId]) -> Vec<u8> {
    let mut out = before.map_or([0; ID], |id| id.0).to_vec();
    out.extend(ids.iter().flat_map(|id| id.0));
    out
}

/// The head after `before` with the objects of `fresh`, and its root bytes.
fn next_head(before: Option<&HeadRecord>, fresh: &[ObjId]) -> (HeadRecord, Vec<u8>) {
    let root = root_bytes(before.and_then(|h| h.root), fresh);
    let number = before.map_or(0, |h| h.number) + 1;
    let head = HeadRecord {
        number,
        root: Some(ObjId::of(&root)),
        payload: format!("commit {number}").into_bytes(),
    };
    (head, root)
}

/// Adds the objects of a put. Only the last ones stay.
fn add_fresh(fresh: &mut Vec<ObjId>, ids: &[ObjId]) {
    fresh.extend(ids);
    let drop = fresh.len().saturating_sub(ROOT_OBJECTS);
    fresh.drain(..drop);
}

/// What a script got done.
#[derive(Default)]
struct Done {
    /// The calls that returned Ok.
    acked: usize,
    /// The calls that may have been made.
    tried: usize,
    /// The epoch of the session.
    epoch: u64,
}

/// Opens the store and runs the calls up to the first error. `ack` gets each
/// acknowledged commit and fsync.
fn drive(
    candidate: &dyn Candidate,
    world: &Arc<dyn World>,
    seed: u64,
    calls: &[Call],
    done: &mut Done,
    ack: &mut dyn FnMut(&str, u64) -> Result<()>,
) -> Result<()> {
    let s = candidate.open(world, OpenMode::Writer)?;
    done.epoch = s.epoch().0;
    ack("open", done.epoch)?;
    let (mut head, mut version): (Option<HeadRecord>, Option<Version>) = s.head()?.unzip();
    let mut fresh = Vec::new();
    let mut ids = Vec::new();
    for (i, call) in calls.iter().enumerate() {
        done.tried = i + 1;
        match call {
            Call::Put { first, count } => {
                let data = objects(seed, *first, *count)?;
                let items: Vec<&[u8]> = data.iter().map(Vec::as_slice).collect();
                put_all(&*s, &items, &mut ids)?;
                add_fresh(&mut fresh, &ids);
            }
            Call::Append(n) => {
                s.log_append(&bytes(seed, *n, RECORD_BYTES)?)?;
            }
            Call::Fsync => s.fsync()?,
            Call::Barrier => s.barrier()?,
            Call::Commit => {
                let (next, root) = next_head(head.as_ref(), &fresh);
                put_all(&*s, &[&root], &mut ids)?;
                version = Some(s.commit(version.as_ref(), &next)?);
                head = Some(next);
                fresh.clear();
            }
        }
        done.acked = i + 1;
        if let Some(word) = call.word() {
            ack(word, i as u64)?;
        }
    }
    Ok(())
}

/// What the store must hold.
#[derive(Clone, Default)]
struct Model {
    head: Option<HeadRecord>,
    /// The records that no commit covers.
    pending: Vec<u64>,
    /// How many of them have an fsync.
    synced: usize,
    /// The last epoch that was seen.
    epoch: u64,
}

impl Model {
    /// The store after one call. `fresh` is of the session.
    fn apply(&mut self, seed: u64, call: &Call, fresh: &mut Vec<ObjId>) -> Result<()> {
        match call {
            Call::Put { first, count } => {
                let data = objects(seed, *first, *count)?;
                let ids: Vec<ObjId> = data.iter().map(|d| ObjId::of(d)).collect();
                add_fresh(fresh, &ids);
            }
            Call::Append(n) => self.pending.push(*n),
            Call::Fsync => self.synced = self.pending.len(),
            Call::Barrier => {}
            Call::Commit => {
                self.head = Some(next_head(self.head.as_ref(), fresh).0);
                self.pending.clear();
                self.synced = 0;
                fresh.clear();
            }
        }
        Ok(())
    }
}

/// What may be in the store after a crash.
struct Allowed {
    /// After the acknowledged calls.
    sure: Model,
    /// The records that may follow.
    maybe: Vec<u64>,
    /// The head of a commit that may be done.
    next: Option<HeadRecord>,
}

impl Allowed {
    fn new(base: &Model, seed: u64, calls: &[Call], done: &Done) -> Result<Allowed> {
        let mut sure = base.clone();
        let mut fresh = Vec::new();
        for call in &calls[..done.acked] {
            sure.apply(seed, call, &mut fresh)?;
        }
        sure.epoch = sure.epoch.max(done.epoch);
        let mut after = sure.clone();
        let mut maybe = Vec::new();
        let mut next = None;
        for call in &calls[done.acked..done.tried] {
            after.apply(seed, call, &mut fresh)?;
            match call {
                Call::Append(n) => maybe.push(*n),
                // At most the last one.
                Call::Commit => next.clone_from(&after.head),
                _ => {}
            }
        }
        Ok(Allowed { sure, maybe, next })
    }

    /// Compares with what the store shows.
    fn check(&self, seen: &Model) -> std::result::Result<(), String> {
        let number = |h: &Option<HeadRecord>| h.as_ref().map_or(0, |h| h.number);
        if seen.epoch <= self.sure.epoch {
            return Err(format!(
                "the epoch is {} after {}",
                seen.epoch, self.sure.epoch
            ));
        }
        if self.next.is_some() && seen.head == self.next {
            return match seen.pending.first() {
                None => Ok(()),
                Some(n) => Err(format!("record {n:x} is in the log after its commit")),
            };
        }
        if seen.head != self.sure.head {
            return Err(format!(
                "the head is number {}, not number {} of the last acknowledged commit",
                number(&seen.head),
                number(&self.sure.head)
            ));
        }
        let all: Vec<u64> = [&self.sure.pending[..], &self.maybe].concat();
        if !all.starts_with(&seen.pending) {
            return Err("the log is not a prefix of the records".into());
        }
        if seen.pending.len() < self.sure.synced {
            return Err(format!(
                "the log has {} records, but {} have an fsync",
                seen.pending.len(),
                self.sure.synced
            ));
        }
        Ok(())
    }
}

/// Why a check stops.
enum Stop {
    /// The store is wrong.
    Bad(String),
    /// The run ends.
    End(StoreError),
}

/// An error of a call after a crash is a wrong store. Unsupported ends the
/// run.
fn wrong(what: &'static str) -> impl Fn(StoreError) -> Stop {
    move |e| match e.kind {
        ErrorKind::Unsupported => Stop::End(e),
        _ => Stop::Bad(format!("{what}: {e}")),
    }
}

/// The bytes of one object, which must be there and match.
fn read_root(s: &dyn Session, id: ObjId) -> std::result::Result<Vec<u8>, Stop> {
    let mut data = None;
    get_all(s, &[id], Exec::Auto, &mut |_, d| {
        data = d.map(<[u8]>::to_vec);
        Ok(())
    })
    .map_err(wrong("the root of the head"))?;
    match data {
        Some(d) if ObjId::of(&d) == id => Ok(d),
        Some(_) => Err(Stop::Bad("the root of the head has wrong bytes".into())),
        None => Err(Stop::Bad("the root of the head is missing".into())),
    }
}

/// Reads a root and its objects. Gives the root before it.
fn read_whole(s: &dyn Session, id: ObjId) -> std::result::Result<Option<ObjId>, Stop> {
    let root = read_root(s, id)?;
    let (ids, rest) = root.as_chunks::<ID>();
    let Some((before, ids)) = ids.split_first().filter(|_| rest.is_empty()) else {
        return Err(Stop::Bad("the root of the head has wrong bytes".into()));
    };
    let ids: Vec<ObjId> = ids.iter().map(|c| ObjId(*c)).collect();
    let mut good = vec![false; ids.len()];
    get_all(s, &ids, Exec::Auto, &mut |i, d| {
        good[i] = d.is_some_and(|d| ObjId::of(d) == ids[i]);
        Ok(())
    })
    .map_err(wrong("an object of the head"))?;
    if let Some(i) = good.iter().position(|g| !g) {
        return Err(Stop::Bad(format!(
            "object {i} of the head is missing or has wrong bytes"
        )));
    }
    Ok((*before != [0; ID]).then_some(ObjId(*before)))
}

/// Every object that the store lists has the bytes of its id.
fn read_all(s: &dyn Session) -> std::result::Result<(), Stop> {
    let n = s.info().max_batch_items.clamp(1, PAGE);
    let mut after: Option<Vec<u8>> = None;
    loop {
        let page = s.scan(after.as_deref(), n).map_err(wrong("scan"))?;
        let mut bad = false;
        get_all(s, &page.items, Exec::Auto, &mut |i, d| {
            bad |= d.is_none_or(|d| ObjId::of(d) != page.items[i]);
            Ok(())
        })
        .map_err(wrong("a listed object"))?;
        if bad {
            return Err(Stop::Bad("a listed object has wrong bytes".into()));
        }
        match page.next {
            Some(next) => after = Some(next),
            None => return Ok(()),
        }
    }
}

/// What a run needs.
pub struct Plan<'a> {
    /// The design under test.
    pub candidate: &'a dyn Candidate,
    /// Makes the world. On real storage each call gives the same store.
    pub make: &'a MakeWorld<'a>,
    /// The seed of the scripts and of the crashes.
    pub seed: u64,
    /// The rounds.
    pub rounds: u64,
    /// The most milliseconds between the first line of a child and its kill.
    pub kill_ms: u64,
    /// Gives the command of the child of a round. A world with a crash
    /// switch does not need it.
    pub spawn: &'a dyn Fn(u64) -> Run<Command>,
}

/// What a run gives.
#[derive(Default)]
pub struct Report {
    /// The rounds in which every check holds.
    pub ok: u64,
    /// Why the other rounds do not hold.
    pub bad: Vec<String>,
    /// The step of each crash, on a world with a crash switch.
    pub steps: Vec<u64>,
    /// The rounds in which the crash came before the script ended.
    pub crashed: u64,
    /// The acknowledged commits.
    pub commits: u64,
    /// The acknowledged fsyncs.
    pub fsyncs: u64,
    /// The log records that were there after a crash.
    pub replayed: u64,
    /// The wall time of each open and its first checks.
    pub reopen_wall_s: Vec<f64>,
    /// The bytes that each open and its first checks read.
    pub reopen_read_bytes: Vec<f64>,
    /// The cost of this process. The work of a child is not in it.
    pub cost: Cost,
}

impl Report {
    /// The metrics.
    pub fn metrics(&self) -> Vec<Metric> {
        let mut out = self.cost.metrics();
        let mut add = |name: &str, v| out.push(Metric::new(name, v));
        add("reopen_wall_s", median(&mut self.reopen_wall_s.clone()));
        add(
            "reopen_read_bytes",
            median(&mut self.reopen_read_bytes.clone()),
        );
        add("rounds_ok_count_info", self.ok as f64);
        out
    }

    /// Counts the acknowledged calls.
    fn count(&mut self, calls: &[Call]) {
        let of = |c: Call| calls.iter().filter(|x| **x == c).count() as u64;
        self.commits += of(Call::Commit);
        self.fsyncs += of(Call::Fsync);
    }
}

/// The numbers of the records of the script, by their bytes.
type Records = HashMap<ObjId, u64>;

struct Loop<'a> {
    plan: &'a Plan<'a>,
    report: Report,
    /// What the last round left.
    model: Model,
    /// The records that can be in the log.
    records: Records,
}

/// Runs the rounds.
pub fn run(plan: &Plan<'_>) -> Run<Report> {
    let world = (plan.make)()?;
    let s = plan.candidate.open(&world, OpenMode::Writer)?;
    if s.head()?.is_some() {
        return Err(Failure::Usage("the store is not empty".into()));
    }
    let model = Model {
        epoch: s.epoch().0,
        ..Model::default()
    };
    s.close()?;
    drop(s);
    let mut l = Loop {
        plan,
        report: Report::default(),
        model,
        records: Records::new(),
    };
    let has_faults = world.faults().is_some();
    let world = has_faults.then_some(world);
    for round in 0..plan.rounds {
        match l.round(round, world.as_ref()) {
            Ok(()) => l.report.ok += 1,
            Err(Stop::Bad(why)) => l.report.bad.push(format!("round {round}: {why}")),
            Err(Stop::End(e)) => return Err(Failure::Store(e)),
        }
    }
    Ok(l.report)
}

impl Loop<'_> {
    /// One round. `world` is the world with a crash switch.
    fn round(
        &mut self,
        round: u64,
        world: Option<&Arc<dyn World>>,
    ) -> std::result::Result<(), Stop> {
        let calls = script(self.plan.seed, round);
        // Only the records since the last covering commit can come again.
        let seed = self.plan.seed;
        let pending = &self.model.pending;
        self.records.retain(|_, n| pending.contains(n));
        for call in &calls {
            if let Call::Append(n) = call {
                let data = bytes(seed, *n, RECORD_BYTES).map_err(Stop::End)?;
                self.records.insert(ObjId::of(&data), *n);
            }
        }
        match world {
            Some(world) => {
                let mark = Mark::new(&**world);
                let ended = self.crash(world, round, &calls);
                let got = ended.and_then(|(done, why)| self.check(world, &calls, &done, why));
                self.report.cost.add(&mark.cost(&**world));
                got
            }
            None => {
                let (done, why) = self.kill(round, &calls).map_err(|e| match e {
                    Failure::Store(e) => Stop::End(e),
                    other => Stop::Bad(other.to_string()),
                })?;
                let world = (self.plan.make)().map_err(|e| Stop::Bad(e.to_string()))?;
                let mark = Mark::new(&*world);
                let got = self.check(&world, &calls, &done, why);
                self.report.cost.add(&mark.cost(&*world));
                got
            }
        }
    }

    /// Runs the script in this process and crashes the world. The text says
    /// what went wrong before the crash.
    fn crash(
        &mut self,
        world: &Arc<dyn World>,
        round: u64,
        calls: &[Call],
    ) -> std::result::Result<(Done, Option<String>), Stop> {
        let no_faults = || Stop::Bad("the crash switch is gone".into());
        let faults: &dyn Faults = world.faults().ok_or_else(no_faults)?;
        let seed = self.plan.seed;
        let step = faults.steps() + choices(seed, round, 2).below(STEPS);
        self.report.steps.push(step);
        faults.crash_at_step(Some(step));
        let mut done = Done::default();
        let ran = drive(
            self.plan.candidate,
            world,
            seed,
            calls,
            &mut done,
            &mut |_, _| Ok(()),
        );
        // An error before the crash is not one of the crash.
        let reached = faults.steps() >= step;
        world.crash();
        self.report.crashed += u64::from(ran.is_err() && reached);
        match ran {
            Err(e) if e.kind == ErrorKind::Unsupported => Err(Stop::End(e)),
            Err(e) if !reached => Ok((done, Some(format!("before the crash: {e}")))),
            _ => Ok((done, None)),
        }
    }

    /// Runs the script in a child and kills it. The text says what the child
    /// did wrong.
    fn kill(&mut self, round: u64, calls: &[Call]) -> Run<(Done, Option<String>)> {
        let wait = choices(self.plan.seed, round, 2).below(self.plan.kill_ms.max(1));
        let mut child = (self.plan.spawn)(round)?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(io("the child"))?;
        let mut text = Vec::new();
        let read = match child.stdout.take() {
            Some(out) => {
                let mut out = BufReader::new(out.take(OUTPUT));
                let first = out.read_until(b'\n', &mut text);
                std::thread::sleep(Duration::from_millis(wait));
                let killed = child.kill();
                first
                    .and(killed)
                    .and_then(|()| out.read_to_end(&mut text).map(|_| ()))
            }
            None => child.kill(),
        };
        let status = child.wait().map_err(io("the child"))?;
        read.map_err(io("the child"))?;
        let (done, end) = parse(&text, calls)?;
        let why = match end {
            End::Error(e) => Some(format!("the child: {e}")),
            End::Open if status.code().is_some() => {
                Some(format!("the child ended by itself: {status}"))
            }
            _ => None,
        };
        self.report.crashed += u64::from(status.code().is_none());
        Ok((done, why))
    }

    /// Opens the store again and checks it.
    fn check(
        &mut self,
        world: &Arc<dyn World>,
        calls: &[Call],
        done: &Done,
        why: Option<String>,
    ) -> std::result::Result<(), Stop> {
        self.report.count(&calls[..done.acked]);
        let allowed = Allowed::new(&self.model, self.plan.seed, calls, done).map_err(Stop::End)?;
        // A later round starts from what is there, also after a bad round.
        self.model = allowed.sure.clone();
        let before = world.meter().snapshot();
        let start = Instant::now();
        let s = self
            .plan
            .candidate
            .open(world, OpenMode::Writer)
            .map_err(wrong("open after the crash"))?;
        let mut seen = Model {
            head: s.head().map_err(wrong("the head"))?.map(|(h, _)| h),
            epoch: s.epoch().0,
            ..Model::default()
        };
        let mut foreign = false;
        s.replay(&mut |_, rec| {
            match self.records.get(&ObjId::of(rec)) {
                Some(n) => seen.pending.push(*n),
                None => foreign = true,
            }
            Ok(())
        })
        .map_err(wrong("replay"))?;
        let root = seen.head.as_ref().and_then(|h| h.root);
        let whole = root.map_or(Ok(None), |id| read_whole(&*s, id));
        self.report
            .reopen_wall_s
            .push(start.elapsed().as_secs_f64());
        let now = world.meter().snapshot();
        let read = |m: &std::collections::BTreeMap<&'static str, u64>| {
            m.get(names::READ_BYTES).copied().unwrap_or(0)
        };
        self.report
            .reopen_read_bytes
            .push((read(&now) - read(&before)) as f64);
        self.report.replayed += seen.pending.len() as u64;

        // Nothing is known of the syncs of a record that is still there, but
        // the known count.
        seen.synced = if seen.head == allowed.sure.head {
            allowed.sure.synced.min(seen.pending.len())
        } else {
            0
        };
        self.model = seen;
        if let Some(why) = why {
            return Err(Stop::Bad(why));
        }
        allowed.check(&self.model).map_err(Stop::Bad)?;
        if foreign {
            return Err(Stop::Bad("the log has a record with wrong bytes".into()));
        }
        let mut at = whole?;
        for _ in 0..ROOTS_BACK {
            let Some(id) = at else { break };
            at = read_whole(&*s, id)?;
        }
        read_all(&*s)?;
        s.close().map_err(wrong("close"))
    }
}

/// How the output of a child ends.
enum End {
    /// In the middle of the script.
    Open,
    /// The script is done.
    Done,
    /// An error stopped it.
    Error(String),
}

/// Reads the lines of a child. A last line with no end is not complete.
fn parse(text: &[u8], calls: &[Call]) -> Run<(Done, End)> {
    let text = String::from_utf8_lossy(text);
    let bad = |line: &str| Failure::Check(format!("the child printed {line:?}"));
    let mut done = Done::default();
    let mut end = End::Open;
    for line in text.split_inclusive('\n') {
        let Some(line) = line.strip_suffix('\n') else {
            break;
        };
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "done" => {
                done.acked = calls.len();
                end = End::Done;
            }
            "error" => end = End::Error(rest.to_string()),
            "unsupported" => {
                let e = StoreError::with(ErrorKind::Unsupported, "child", rest);
                return Err(Failure::Store(e));
            }
            "open" => done.epoch = rest.parse().map_err(|_| bad(line))?,
            "fsync" | "commit" => {
                let i: usize = rest.parse().map_err(|_| bad(line))?;
                if calls.get(i).and_then(Call::word) != Some(word) || i < done.acked {
                    return Err(bad(line));
                }
                done.acked = i + 1;
            }
            _ => return Err(bad(line)),
        }
    }
    // The calls up to the next line may be done, and that line may not be
    // printed yet.
    let rest = &calls[done.acked..];
    done.tried = match rest.iter().position(|c| c.word().is_some()) {
        Some(k) => done.acked + k + 1,
        None => calls.len(),
    };
    Ok((done, end))
}

/// The work of a child: runs the script of a round and prints one line for
/// each acknowledged commit and fsync.
pub fn child(
    candidate: &dyn Candidate,
    world: &Arc<dyn World>,
    seed: u64,
    round: u64,
    out: &mut dyn Write,
) -> Run<()> {
    let calls = script(seed, round);
    let mut done = Done::default();
    let ran = drive(candidate, world, seed, &calls, &mut done, &mut |word, n| {
        writeln!(out, "{word} {n}")
            .and_then(|()| out.flush())
            .map_err(|e| StoreError::with(ErrorKind::Io, "child.print", e))
    });
    let last = match ran {
        Ok(()) => "done".to_string(),
        Err(e) => {
            let word = match e.kind {
                ErrorKind::Unsupported => "unsupported",
                _ => "error",
            };
            format!("{word} {}", e.to_string().replace('\n', " "))
        }
    };
    writeln!(out, "{last}")
        .and_then(|()| out.flush())
        .map_err(io("the output of the child"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: u64 = 1;

    fn model(head: Option<HeadRecord>, pending: &[u64], epoch: u64) -> Model {
        Model {
            head,
            pending: pending.to_vec(),
            synced: 0,
            epoch,
        }
    }

    /// The outcomes that a script allows.
    fn allowed(calls: &[Call], acked: usize, tried: usize) -> Allowed {
        let done = Done {
            acked,
            tried,
            epoch: 5,
        };
        Allowed::new(&Model::default(), SEED, calls, &done).unwrap()
    }

    #[test]
    fn the_log_must_be_a_prefix_with_every_synced_record_once() {
        let calls = [
            Call::Append(1),
            Call::Append(2),
            Call::Fsync,
            Call::Append(3),
            Call::Append(4),
        ];
        let a = allowed(&calls, 4, 5);
        for good in [&[1, 2][..], &[1, 2, 3], &[1, 2, 3, 4]] {
            assert_eq!(a.check(&model(None, good, 6)), Ok(()));
        }
        for bad in [
            &[][..],
            &[1],
            &[2, 1],
            &[1, 3],
            &[1, 2, 2],
            &[1, 2, 4],
            &[1, 2, 3, 4, 4],
        ] {
            assert!(a.check(&model(None, bad, 6)).is_err(), "{bad:?}");
        }
        // The epoch must grow.
        assert!(a.check(&model(None, &[1, 2], 5)).is_err());
    }

    #[test]
    fn a_commit_that_did_not_return_may_be_done() {
        let calls = [
            Call::Commit,
            Call::Put { first: 1, count: 2 },
            Call::Append(3),
            Call::Fsync,
            Call::Commit,
        ];
        let first = next_head(None, &[]).0;
        let data = objects(SEED, 1, 2).unwrap();
        let ids: Vec<ObjId> = data.iter().map(|d| ObjId::of(d)).collect();
        let second = next_head(Some(&first), &ids).0;
        let a = allowed(&calls, 4, 5);
        assert_eq!(a.check(&model(Some(first.clone()), &[3], 6)), Ok(()));
        assert_eq!(a.check(&model(Some(second.clone()), &[], 6)), Ok(()));
        // The old head with a lost record; the new head with a covered one.
        assert!(a.check(&model(Some(first.clone()), &[], 6)).is_err());
        assert!(a.check(&model(Some(second.clone()), &[3], 6)).is_err());
        assert!(a.check(&model(None, &[3], 6)).is_err());
        // Before the call it must not be there, and after Ok it must.
        assert!(
            allowed(&calls, 4, 4)
                .check(&model(Some(second.clone()), &[], 6))
                .is_err()
        );
        assert!(
            allowed(&calls, 5, 5)
                .check(&model(Some(first), &[3], 6))
                .is_err()
        );
    }

    #[test]
    fn the_lines_of_a_child_give_what_is_sure_and_what_may_be() {
        let calls = [
            Call::Append(1),
            Call::Fsync,
            Call::Append(2),
            Call::Commit,
            Call::Append(3),
            Call::Barrier,
        ];
        let read = |text: &str| {
            let (done, _) = parse(text.as_bytes(), &calls).unwrap();
            (done.acked, done.tried, done.epoch)
        };
        assert_eq!(read(""), (0, 2, 0));
        assert_eq!(read("open 7\n"), (0, 2, 7));
        assert_eq!(read("open 7\nfsync 1\n"), (2, 4, 7));
        assert_eq!(read("open 7\nfsync 1\ncommit 3"), (2, 4, 7));
        assert_eq!(read("open 7\nfsync 1\ncommit 3\n"), (4, 6, 7));
        assert_eq!(read("open 7\nfsync 1\ncommit 3\ndone\n"), (6, 6, 7));
        for bad in ["fsync 3\n", "commit 99\n", "hello\n", "fsync 1\nfsync 1\n"] {
            assert!(parse(bad.as_bytes(), &calls).is_err(), "{bad}");
        }
    }
}
