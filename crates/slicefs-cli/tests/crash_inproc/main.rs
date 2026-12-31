//! The in-process crash suite (VT-04, #388).
//!
//! A round: host A (an `App` whose backend is the fault hook of `fault.rs`)
//! runs a load and halts at a stop point, and keeps its lease. Host B (a
//! second `App` on the same store and the same `ManualClock`) takes the
//! branch by the lease rules after `expire` of virtual time, replays the
//! write log of A from a copy of its journal folder, and runs GC through
//! `gc_report`. The tree of B is then checked by the `check` of the
//! `crash_load` example, in crashed mode.
//!
//! No wait of a round is on the real clock: each wait is a clock wait, or an
//! event wait under the watchdog of the test.
#![allow(dead_code, reason = "the crash_load modules have parts that this target does not use")]

#[path = "../../examples/crash_load/content.rs"]
mod content;
#[path = "../../examples/crash_load/model.rs"]
mod model;
#[path = "../../examples/crash_load/journal.rs"]
mod journal;
#[path = "../../examples/crash_load/check.rs"]
mod check;
#[path = "../../examples/crash_load/load.rs"]
mod load;

mod commit_retry;
mod control;
mod fault;
mod hosts;
mod ops;
mod oracle;
mod seeds;
mod two_roots;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use slicefs_cli::gc::{gc_report, GcOptions};
use storage_engine::ManualClock;
use tempfile::TempDir;

use crate::fault::{Class, HostFault, StopAt, COMMIT_THREAD, RENEW_THREAD};
use crate::hosts::{HostA, HostB, Lines, COMMIT_INTERVAL, EXPIRE, LIMIT, POLL, RENEW, TEARDOWN_PACE};
use crate::journal::Journal;
use crate::model::{Digest, Op};
use crate::seeds::{RoundPlan, Stop};

/// The real time that a test may take; then the process aborts.
const WATCHDOG: Duration = Duration::from_secs(300);
/// The clock caps of a round, a little under the watchdog: a sleep that no
/// test moves, and an advance whose threads do not come back, panic with the
/// name of the thread before the watchdog aborts.
const SLEEP_CAP: Duration = Duration::from_secs(240);
const SETTLE_CAP: Duration = Duration::from_secs(240);
/// The name of the load thread of host A.
const LOAD: &str = "host-a-load";
/// The seed of the tracer round.
const SEED: u64 = 0x4601_0000_0000_0001;

/// A real-time watchdog: the process aborts when the test has not dropped
/// the returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// The tag of write `i` of a seed.
fn tag(seed: u64, i: u64) -> u64 {
    content::splitmix(seed ^ i)
}

/// The fixed load of the tracer round: the fsync covers the first two
/// writes; the last write has no fsync.
fn tracer_ops(seed: u64) -> Vec<Op> {
    let f = "d1/f2".to_string();
    vec![
        Op::Mkdir("d1".into()),
        Op::Create(f.clone()),
        Op::Write { path: f.clone(), off: 0, len: 300_000, tag: tag(seed, 1) },
        Op::Write { path: f.clone(), off: 200_000, len: 150_000, tag: tag(seed, 2) },
        Op::Fsync(f.clone()),
        Op::Write { path: f, off: 400_000, len: 50_000, tag: tag(seed, 3) },
    ]
}

/// The bytes `[off, off + len)` of `path` on `fs`, or the errno.
fn read_range(fs: &slicefs_cli::filesystem::SliceFsFilesystem, path: &str, off: u64, len: u64) -> Result<Vec<u8>, i32> {
    let mut ino = 1;
    for part in path.split('/') {
        ino = fs.test_lookup(ino, part)?.0;
    }
    fs.test_read(ino, off, len as u32)
}

/// A round of the suite: the load of host A, the stop, and the clock steps
/// of the load.
struct Round {
    seed: u64,
    ops: Vec<Op>,
    stop: StopAt,
    /// The commit interval of the commit timer of host A.
    commit_interval: Duration,
    /// The load moves the clock by `.1` after op `.0` (the clock script), so
    /// that the background threads of host A make their store calls during
    /// the load.
    script: Vec<(u64, Duration)>,
    /// The index in `ops` of a write that B must read back (inside an fsync).
    read_back: Option<usize>,
    /// With the after-op stop: the load fires the stop after op `k`, not
    /// after its last op.
    after: Option<u64>,
    /// With the after-op stop: the label of the stop after the last op
    /// (`None`: `after-op:<k>`).
    end_label: Option<&'static str>,
    /// The name of the stop in the failure line.
    kind: &'static str,
}

impl Round {
    fn new(seed: u64, ops: Vec<Op>, stop: StopAt) -> Round {
        let kind = if stop == StopAt::AfterOp { "after-op" } else { "visit" };
        Round { seed, ops, stop, commit_interval: COMMIT_INTERVAL, script: Vec::new(), read_back: None, after: None, end_label: None, kind }
    }

    /// The round of a seeded plan.
    fn of(plan: &RoundPlan) -> Round {
        let mut round = Round::new(plan.seed, plan.ops.clone(), plan.stop.at());
        round.commit_interval = plan.commit_interval;
        round.script = plan.script.clone();
        round.kind = plan.stop.name();
        match plan.stop {
            Stop::AfterOp { k } => round.after = Some(k),
            Stop::End => round.end_label = Some("end"),
            _ => {}
        }
        round
    }
}

/// The bytes B read back of the `read_back` write (or the errno), and the
/// bytes it must read.
type ReadBack = (Result<Vec<u8>, i32>, Vec<u8>);

/// What a round saw. All facts come before the teardown, and the asserts
/// come after it, so a red assert does not leave host A halted.
struct Seen {
    /// The label of the stop; `None` when the stop target was not reached.
    label: Option<String>,
    halted: Vec<String>,
    visits: u64,
    per_label: BTreeMap<String, u64>,
    threads: BTreeSet<String>,
    open_used: Duration,
    lines: Vec<String>,
    report: Result<String, String>,
    synced: Option<ReadBack>,
    journal: Option<Journal>,
    /// The text of the model journal.
    journal_text: Option<String>,
    checked: Result<Vec<String>, String>,
    /// The tree of B that the check read.
    tree: Option<Digest>,
    b_ended: bool,
    a_ended: bool,
    parked: usize,
    sleepers: usize,
    next_deadline: Option<Duration>,
    /// The real time of the round, from the seed to the end of the teardown.
    real: Duration,
}

impl Seen {
    /// Print the facts of the round (`--nocapture`).
    fn print(&self, name: &str) {
        eprintln!("{name}: stop {:?}; visits {}; halted {:?}; B open after {:?} of virtual time; real time {:?}", self.label, self.visits, self.halted, self.open_used, self.real);
        eprintln!("{name}: visits per label {:?}", self.per_label);
        eprintln!("{name}: threads {:?}", self.threads);
        eprintln!("{name}: gc {:?}", self.report);
        eprintln!("{name}: check {:?}", self.checked);
    }

    /// The asserts of each round with a stop: B waited for the lease, GC
    /// ran, the tree passed the check, and no thread is left.
    fn assert_taken_over(&self) {
        let label = self.label.as_deref().unwrap_or_else(|| panic!("stop target not reached (visits {:?})", self.per_label));
        assert!(self.open_used >= EXPIRE, "B took the branch after {:?} of virtual time (expire {EXPIRE:?}); stop {label}", self.open_used);
        assert!(self.lines.iter().any(|l| l.contains("waiting")), "no waiting line: {:?}", self.lines);
        let report = self.report.as_ref().expect("gc on B");
        assert!(report.lines().any(|l| l.starts_with("gc: freed ")), "{report}");
        if let Some((got, want)) = &self.synced {
            assert!(got.as_ref().expect("read of the fsynced write on B") == want, "the fsynced write reads back other bytes on B");
        }
        self.checked.as_ref().unwrap_or_else(|e| panic!("{e}"));
        self.assert_ended();
    }

    /// The teardown leaves no thread: each stop helper ended, and no thread
    /// of A or B waits on the clock.
    fn assert_ended(&self) {
        assert!(self.b_ended, "the stop helper of host B did not end cleanly");
        assert!(self.a_ended, "the stop helper of host A did not end cleanly");
        assert_eq!(self.parked, 0, "a thread of host A is still halted");
        assert_eq!(self.sleepers, 0, "a thread still sleeps on the clock");
        assert_eq!(self.next_deadline, None, "a thread still waits on the clock");
    }
}

/// Start `ops` on host A on the load thread, with the model journal records
/// (S before an op, D after it, F after an fsync) in `journal`. Before each
/// op the load looks at the fault: when the stop fired, the load halts there
/// (the op boundary is the hook point of the load thread). An op that fails
/// after the stop fired (a halted store call that was released) ends the
/// load. With the after-op stop, the load fires the stop after its last op.
/// The load sends the count of the ops that it ended, when it ends or halts
/// at an op boundary.
fn start_load(a: &HostA, clock: &Arc<ManualClock>, round: &Round, journal: &Path) -> (JoinHandle<()>, mpsc::Receiver<u64>) {
    let (fs, fault, path, clock) = (Arc::clone(&a.fs), Arc::clone(&a.fault), journal.to_path_buf(), Arc::clone(clock));
    let (ops, seed, script, after, end_label) = (round.ops.clone(), round.seed, round.script.clone(), round.after, round.end_label);
    let (tx, rx) = mpsc::channel::<u64>();
    let load = std::thread::Builder::new()
        .name(LOAD.into())
        .spawn(move || {
            // No sync: the round stops no system (#490).
            let mut w = journal::Writer::create_with(&path, 0, seed, "none", false).unwrap();
            let mut k = 0;
            for op in &ops {
                if fault.label().is_some() {
                    let _ = tx.send(k);
                    fault.halt(&format!("{LOAD}:op:{}", k + 1));
                    return;
                }
                k += 1;
                w.start(k, op).unwrap();
                match ops::exec_fs(&fs, op) {
                    Ok(()) => {}
                    Err(_) if fault.label().is_some() => return,
                    Err(e) => panic!("op {k} {}: errno {e}", op.text()),
                }
                w.done(k).unwrap();
                if op.is_sync() {
                    w.fsynced(k).unwrap();
                }
                for &(_, d) in script.iter().filter(|(at, _)| *at == k) {
                    clock.advance(d);
                }
                if after == Some(k) && fault.stop_at() == StopAt::AfterOp {
                    fault.fire(&format!("after-op:{k}"));
                }
            }
            if fault.stop_at() == StopAt::AfterOp {
                fault.fire(&end_label.map_or_else(|| format!("after-op:{k}"), str::to_string));
            }
            let _ = tx.send(k);
        })
        .unwrap();
    (load, rx)
}

/// Wait (an event wait, bounded) until the load ended, halted at an op
/// boundary, or halted inside a store call.
fn wait_load(fault: &HostFault, rx: &mpsc::Receiver<u64>) {
    let most = (SLEEP_CAP.as_millis() / TEARDOWN_PACE.as_millis()) as u64;
    for _ in 0..most {
        // real time: event poll: the end or the halt of the load of host A
        match rx.recv_timeout(TEARDOWN_PACE) {
            Ok(_) => return,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if fault.halted().iter().any(|l| l.starts_with(LOAD)) {
                    return;
                }
            }
        }
    }
    panic!("the load of host A did not end or halt in {SLEEP_CAP:?}; halted {:?}", fault.halted());
}

/// Run one round on its own clock and its own temp folders.
fn run_round(round: &Round) -> Seen {
    let t0 = Instant::now();
    let clock = ManualClock::with_caps(SLEEP_CAP, SETTLE_CAP);
    let dir = TempDir::new().unwrap();
    let store = hosts::seeded(&clock, dir.path());
    let (a_local, b_local) = (dir.path().join("a-local"), dir.path().join("b-local"));

    let fault = HostFault::with_stop(Arc::clone(&clock), POLL, round.stop);
    let a = HostA::start_with(&clock, &store, &a_local, &fault, round.commit_interval);
    let journal_path = dir.path().join("journal.txt");
    let (load, rx) = start_load(&a, &clock, round, &journal_path);
    wait_load(&fault, &rx);
    let mut seen = Seen {
        label: fault.label().map(str::to_string),
        halted: Vec::new(),
        visits: fault.visits(),
        per_label: fault.per_label(),
        threads: BTreeSet::new(),
        open_used: Duration::ZERO,
        lines: Vec::new(),
        report: Err("B did not start".into()),
        synced: None,
        journal: None,
        journal_text: None,
        checked: Err("B did not start".into()),
        tree: None,
        b_ended: true,
        a_ended: false,
        parked: 0,
        sleepers: 0,
        next_deadline: None,
        real: Duration::ZERO,
    };
    if seen.label.is_some() {
        // Settle the loops of A (the clock does not move), then the disk of A
        // moves to B.
        clock.advance(Duration::ZERO);
        let lines = Lines::default();
        let app_b = hosts::app(&clock, 0xb2, None);
        hosts::copy_journal(&a.app, &app_b, &store, &a_local, &b_local);
        drop(app_b);

        let (b, open_used) = HostB::start(&clock, &store, &b_local, &lines);
        seen.open_used = open_used;
        seen.report = clock.drive(POLL, LIMIT, || gc_report(&b.app, &store, &GcOptions::default())).map_err(|e| e.to_string());
        if let Some(i) = round.read_back {
            let Op::Write { ref path, off, len, tag } = round.ops[i] else { panic!("op {i} is not a write") };
            let mut want = vec![0u8; len as usize];
            content::fill(tag, off, &mut want);
            seen.synced = Some((read_range(&b.started.fs, path, off, len), want));
        }
        let text = std::fs::read_to_string(&journal_path).unwrap();
        let journal = journal::parse(&text).unwrap();
        let label = seen.label.clone().unwrap_or_default();
        let visit = match round.stop {
            StopAt::AfterOp => journal.hi(),
            StopAt::Visit { n, .. } => n,
        };
        let stop = oracle::Stop { seed: round.seed, kind: round.kind, visit, label: &label };
        seen.checked = match oracle::check_tree(&b.started.fs, &journal, &stop) {
            Ok((out, tree)) => {
                seen.tree = Some(tree);
                Ok(out.lines(journal.proc))
            }
            Err(e) => Err(e),
        };
        seen.journal = Some(journal);
        seen.journal_text = Some(text);
        seen.lines = lines.all();
        seen.b_ended = b.teardown(&clock);
    }
    seen.halted = fault.halted();
    seen.threads = fault.threads();
    seen.a_ended = a.teardown_with(&clock, Some(load));
    seen.parked = fault.parked();
    seen.sleepers = clock.sleepers();
    seen.next_deadline = clock.next_deadline();
    seen.real = t0.elapsed();
    seen
}

/// One round with an after-op stop. Host A halts after its last op and keeps
/// its lease; host B takes the branch only after `expire` of virtual time,
/// replays the write log of A, collects, and its tree passes the check.
#[test]
fn a_halted_host_a_is_taken_over_by_host_b() {
    let _dog = watchdog("a_halted_host_a_is_taken_over_by_host_b", WATCHDOG);
    let mut round = Round::new(SEED, tracer_ops(SEED), StopAt::AfterOp);
    // The second write (inside the fsync) as B reads it.
    round.read_back = Some(3);
    let seen = run_round(&round);
    seen.print("tracer");
    seen.assert_taken_over();
    assert!(seen.journal.as_ref().is_some_and(|j| j.lo > 0), "the model journal has no F record");
}

/// The bytes of a file larger than one pack of host A (32 MiB by default).
const OVER_A_PACK: u64 = (32 << 20) + (1 << 20);

/// A halt inside a store call of a background thread or of the load is
/// taken over: the n-th call of a class halts host A in a clock wait, the
/// clock still settles, B takes over after `expire`, and the tree passes
/// the check (D-02, D-03).
#[test]
fn a_halt_inside_a_store_call_is_taken_over() {
    let _dog = watchdog("a_halt_inside_a_store_call_is_taken_over", WATCHDOG);
    let seed = SEED + 1;

    // The first renewal of the lease: the load moves the clock past
    // `renew / 2` after the fsync.
    let mut renew = Round::new(seed, tracer_ops(seed), StopAt::Visit { class: Class::RenewSwap, n: 1 });
    renew.script = vec![(5, RENEW / 2 + POLL)];
    // The first timed commit: a commit interval inside the round, and the
    // load moves the clock past it after the fsync (before the first renewal).
    let mut commit = Round::new(seed, tracer_ops(seed), StopAt::Visit { class: Class::CommitSwap, n: 1 });
    commit.commit_interval = Duration::from_secs(3);
    commit.script = vec![(5, Duration::from_secs(4))];
    // The first pack write: a file larger than one pack.
    let f = "d1/f2".to_string();
    let big = vec![
        Op::Mkdir("d1".into()),
        Op::Create(f.clone()),
        Op::Write { path: f.clone(), off: 0, len: OVER_A_PACK, tag: tag(seed, 1) },
        Op::Fsync(f.clone()),
        Op::Write { path: f, off: 4096, len: 8192, tag: tag(seed, 2) },
    ];
    let pack = Round::new(seed, big, StopAt::Visit { class: Class::PackWrite, n: 1 });

    for (name, round, thread, call) in [
        ("renew", &renew, RENEW_THREAD, "values.swap:Branch"),
        ("commit", &commit, COMMIT_THREAD, "values.swap:Branch"),
        ("pack", &pack, LOAD, "packs.write"),
    ] {
        let seen = run_round(round);
        seen.print(name);
        seen.assert_taken_over();
        let label = seen.label.as_deref().unwrap_or_default();
        assert!(label.starts_with(&format!("{thread}:{call}")), "round {name}: the stop is at {label}, not at {thread}:{call}");
        if thread == LOAD {
            // The load halted inside an op: the model journal has S and no D
            // for it.
            let j = seen.journal.as_ref().expect("the model journal");
            assert!(j.hi() > 0 && !j.done[j.hi() as usize - 1], "round {name}: op {} of the load has a D record", j.hi());
        }
    }
}

/// The count of the open file descriptors of this process.
fn open_fds() -> usize {
    std::fs::read_dir("/dev/fd").map_or(0, Iterator::count)
}

/// The rounds of `a_halted_host_settles_the_clock_and_ends`.
const ROUNDS: u64 = 20;

/// Rounds with a halt on the renew thread end with no thread and no open
/// file left (D-03, T-46-31): after each teardown each stop helper ended and
/// nothing waits on the clock of the round, and the count of open file
/// descriptors after the last round is at most the count after round 2. No
/// wall-clock value is asserted (D-08); the real time is printed.
///
/// The rounds run in a child process of their own (#756): `/dev/fd` lists
/// the descriptors of the whole process, and the other tests of this binary
/// run in parallel threads of the same process, so in this process the
/// count also has their descriptors. The child runs only
/// [`halted_host_rounds_child`].
#[test]
fn a_halted_host_settles_the_clock_and_ends() {
    let _dog = watchdog("a_halted_host_settles_the_clock_and_ends", WATCHDOG);
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "halted_host_rounds_child", "--ignored", "--nocapture", "--test-threads", "1"])
        .env(HALTED_CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    eprint!("{stderr}");
    assert!(out.status.success(), "the rounds in the child process failed: {}", out.status);
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "the child process ran no round");
}

/// The variable that makes [`halted_host_rounds_child`] run its rounds.
const HALTED_CHILD: &str = "CRASH_INPROC_HALTED_CHILD";

/// The rounds of [`a_halted_host_settles_the_clock_and_ends`], in a process
/// with no other test (#756).
#[test]
#[ignore = "runs as the child of a_halted_host_settles_the_clock_and_ends, with CRASH_INPROC_HALTED_CHILD set"]
fn halted_host_rounds_child() {
    if std::env::var_os(HALTED_CHILD).is_none() {
        return;
    }
    let mut fds = Vec::new();
    for i in 0..ROUNDS {
        // A watchdog for each round: a round that hangs fails the test.
        let _dog = watchdog("a_halted_host_settles_the_clock_and_ends", WATCHDOG);
        let seed = SEED + 0x100 + i;
        let mut round = Round::new(seed, tracer_ops(seed), StopAt::Visit { class: Class::RenewSwap, n: 1 });
        round.script = vec![(5, RENEW / 2 + POLL)];
        let seen = run_round(&round);
        fds.push(open_fds());
        eprintln!("rounds: round {} stop {:?}; real time {:?}; open fds {}", i + 1, seen.label, seen.real, fds[i as usize]);
        seen.assert_taken_over();
    }
    assert!(fds[ROUNDS as usize - 1] <= fds[1], "open file descriptors grew over the rounds: {fds:?}");
}

/// The text of a panic payload.
fn panic_text(e: &(dyn std::any::Any + Send)) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_else(|| "a panic with no text".into())
}

/// `f`, with a panic as its text.
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| panic_text(&*e))
}

/// The failure line of the round of `plan`: the seed, the stop, the label
/// and the command that runs the round again. A line of the oracle has them.
fn failure(plan: &RoundPlan, label: Option<&str>, why: String) -> String {
    if why.contains("run it again:") {
        return why;
    }
    format!(
        "crash round FAIL seed={:016x} stop={} visit={} label={}: {why}; run it again: {}={:016x} cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture",
        plan.seed,
        plan.stop.name(),
        plan.stop.count(),
        label.unwrap_or("-"),
        seeds::SEED_VAR,
        plan.seed
    )
}

/// Run and check the round of `seed` (D-02, D-06). `Err` is its failure line.
fn seeded(seed: u64) -> Result<Seen, String> {
    let plan = seeds::plan(seed);
    let name = format!("seed {seed:016x}");
    eprintln!(
        "{name}: {} ops; clock script {:?}; stop {:?}; sure {:?}",
        plan.ops.len(),
        plan.script.iter().map(|(k, d)| (k, d.as_secs_f64())).collect::<Vec<_>>(),
        plan.stop,
        plan.sure
    );
    // A watchdog for each round: a round that hangs fails the test.
    let _dog = watchdog("crash round", WATCHDOG);
    let seen = caught(|| run_round(&Round::of(&plan))).map_err(|e| failure(&plan, None, e))?;
    seen.print(&name);
    let Some(label) = seen.label.as_deref() else {
        let why = format!("stop target not reached: class {} n {}; visits per label {:?}", plan.stop.name(), plan.stop.count(), seen.per_label);
        return Err(failure(&plan, None, why));
    };
    caught(|| seen.assert_taken_over()).map_err(|e| failure(&plan, Some(label), e))?;
    Ok(seen)
}

/// The seed of `one_seed` when `SLICEFS_CRASH_SEED` is not set: a stop at
/// a commit swap.
const ONE_SEED: u64 = 0x4602_0000_0000_0002;

/// One seeded round: the seed of `SLICEFS_CRASH_SEED`, or `ONE_SEED`. A
/// failed round prints the command that runs it again (D-06).
#[test]
fn one_seed() {
    let seed = seeds::seed_from_env().unwrap_or(ONE_SEED);
    if let Err(line) = seeded(seed) {
        panic!("{line}");
    }
}

/// The most rounds that `crash_rounds` runs at a time.
const WORKERS: usize = 4;

/// The end of one round of `crash_rounds`: its seed, and its stop label and
/// real time, or its failure line.
type Ended = (u64, Result<(String, Duration), String>);

/// A stop label with no op or call number at its end, for the counts of a run.
fn label_kind(label: &str) -> String {
    label.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(':').to_string()
}

/// `SLICEFS_CRASH_SEEDS` rounds (6 when it is not set), at most `WORKERS`
/// at a time, each on its own `ManualClock` and its own temp folders (D-07).
/// Each failed round gives its failure line, and the test fails at the end
/// with all of them. No wall-clock value is asserted (D-08); the real time
/// and the stop labels of the run are printed.
#[test]
fn crash_rounds() {
    let seeds = seeds::seed_list(seeds::count_from_env());
    let t0 = Instant::now();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Ended>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for w in 0..WORKERS.min(seeds.len()) {
            let (seeds, next, results) = (&seeds, &next, &results);
            std::thread::Builder::new()
                .name(format!("crash-round-{w}"))
                .spawn_scoped(s, move || {
                    while let Some(&seed) = seeds.get(next.fetch_add(1, Ordering::SeqCst)) {
                        let r = seeded(seed).map(|seen| (seen.label.unwrap_or_default(), seen.real));
                        results.lock().unwrap_or_else(PoisonError::into_inner).push((seed, r));
                    }
                })
                .unwrap();
        }
    });
    let results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut fails = Vec::new();
    let mut slowest = (0, Duration::ZERO);
    for (seed, r) in results {
        match r {
            Ok((label, real)) => {
                *kinds.entry(label_kind(&label)).or_default() += 1;
                if real > slowest.1 {
                    slowest = (seed, real);
                }
            }
            Err(line) => fails.push(line),
        }
    }
    eprintln!(
        "crash_rounds: {} rounds in {:?} of real time; slowest round seed {:016x} {:?}; open fds {}",
        seeds.len(),
        t0.elapsed(),
        slowest.0,
        slowest.1,
        open_fds()
    );
    eprintln!("crash_rounds: stop labels {kinds:?}");
    assert!(fails.is_empty(), "{} of {} crash rounds failed:\n{}", fails.len(), seeds.len(), fails.join("\n"));
}

/// The seeds of a run hit each stop class: the 6 default seeds, and the
/// seeds of the count of this run (`SLICEFS_CRASH_SEEDS`). The plan of a
/// seed is a pure function of it, for many seeds. Plans only: no store.
#[test]
fn the_fixed_seeds_hit_every_kind_of_stop() {
    for count in [seeds::DEFAULT_ROUNDS, seeds::count_from_env()] {
        let classes: Vec<&str> = seeds::seed_list(count).iter().map(|&s| seeds::plan(s).stop.name()).collect();
        let hit: BTreeSet<&str> = classes.iter().copied().collect();
        assert_eq!(hit.len() as u64, count.min(seeds::CLASSES), "the {count} seeds of a run have the stop classes {classes:?}");
    }
    let others = (0..600).map(|i| content::splitmix(i ^ 0x4602));
    for seed in seeds::seed_list(600).into_iter().chain(others) {
        let plan = seeds::plan(seed);
        assert_eq!(plan, seeds::plan(seed), "seed {seed:016x}: two plans differ");
        assert_eq!(plan.stop.index(), seeds::class_of(seed), "seed {seed:016x}");
    }
}

/// The env values parse strictly (T-46-04).
#[test]
fn the_env_values_parse_strictly() {
    assert_eq!(seeds::parse_seed("4602000000000002"), Some(0x4602_0000_0000_0002));
    assert_eq!(seeds::parse_seed("FFFFFFFFFFFFFFFF"), Some(u64::MAX));
    for bad in ["", "xyz", "460200000000002", "46020000000000020", "+602000000000002", " 602000000000002", "0x02000000000002"] {
        assert_eq!(seeds::parse_seed(bad), None, "{bad:?}");
    }
    assert_eq!(seeds::parse_count("1"), Some(1));
    assert_eq!(seeds::parse_count("1000"), Some(1000));
    for bad in ["", "0", "1001", "+5", "-1", "5 ", "abc", "99999"] {
        assert_eq!(seeds::parse_count(bad), None, "{bad:?}");
    }
}

/// The seed of the control round.
const CONTROL_SEED: u64 = 0x4603_0000_0000_0001;

/// The control round (D-04, D-10): a live host A that renews on the shared
/// clock keeps host B out. The open of B ends with the busy error before
/// `expire` of virtual time (it saw a renewal change the record), and A
/// still writes, fsyncs and commits after it.
#[test]
fn a_live_host_a_keeps_the_branch_busy_for_host_b() {
    let _dog = watchdog("a_live_host_a_keeps_the_branch_busy_for_host_b", WATCHDOG);
    let live = control::live_round(CONTROL_SEED);
    live.print();
    control::assert_kept(&live);
}

/// The seed of `a_seed_replays_the_same_round`: a stop at a renewal.
const REPLAY_SEED: u64 = 0x4602_0000_0000_0003;

/// The same seed run twice gives the same ops, the same stop target and the
/// same model journal. The tree of B is compared when the two stop labels
/// are equal (D-02: a store call that the flusher makes can change which
/// thread makes the n-th call). The two rounds run at the same time.
#[test]
fn a_seed_replays_the_same_round() {
    let (one, two) = (seeds::plan(REPLAY_SEED), seeds::plan(REPLAY_SEED));
    let texts = |p: &RoundPlan| p.ops.iter().map(Op::text).collect::<Vec<_>>();
    assert_eq!(texts(&one), texts(&two), "the ops of the seed");
    assert_eq!((one.stop, &one.script), (two.stop, &two.script), "the stop and the clock script of the seed");
    let (a, b) = std::thread::scope(|s| {
        let run = |name: &str| std::thread::Builder::new().name(name.into()).spawn_scoped(s, || seeded(REPLAY_SEED)).unwrap();
        let (a, b) = (run("replay-1"), run("replay-2"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (a, b) = (a.unwrap_or_else(|e| panic!("{e}")), b.unwrap_or_else(|e| panic!("{e}")));
    assert!(a.journal_text.is_some(), "no model journal");
    assert_eq!(a.journal_text, b.journal_text, "the model journals of two runs of seed {REPLAY_SEED:016x}");
    if a.label == b.label {
        assert!(a.tree.is_some(), "no tree of B");
        assert_eq!(a.tree, b.tree, "the trees of B of two runs of seed {REPLAY_SEED:016x} (stop {:?})", a.label);
    } else {
        eprintln!("replay: the stop labels differ ({:?}, {:?}): the trees are not compared", a.label, b.label);
    }
}

/// MULTI-04 (61-04): host A has two writers of one `App`, the roots `crash`
/// and `crash-b`, that one halt stops. It is not a store process (no
/// `StoreHost`, no join; IN-06 of the Phase 61 review): the replay of a joined
/// root after a crash of a store process is in `multi-mount.sh` step 6
/// (Linux). Host B mounts `crash-b`, then `crash`, each alone:
/// each mount has one Replayed line, which names its own branch, and none
/// of the other; its tree passes the check of its own journal and has no
/// file of the other root. One round for each seed of `two_roots::SEEDS`.
#[test]
fn two_roots_replay_their_own_logs() {
    for seed in two_roots::SEEDS {
        let _dog = watchdog("two_roots_replay_their_own_logs", WATCHDOG);
        let seen = two_roots::round(seed, false);
        seen.print("two-roots");
        seen.assert_own_logs();
    }
}

/// R6 (Pitfall 2): as `two_roots_replay_their_own_logs`, but while host B
/// has `crash-b` mounted, a GC runs until it is idle: it ends the dead lease
/// of `crash`. Then host B mounts `crash`: it replays its write log, every
/// file of `crash` reads back with the bytes of its ops, and scrub of the
/// store finds no damage.
#[test]
fn gc_between_the_crash_and_the_remount_of_a() {
    for seed in two_roots::SEEDS {
        let _dog = watchdog("gc_between_the_crash_and_the_remount_of_a", WATCHDOG);
        let seen = two_roots::round(seed, true);
        seen.print("gc-between");
        seen.assert_own_logs();
    }
}
