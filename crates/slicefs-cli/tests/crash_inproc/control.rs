//! The control round (D-04, D-10): host A is live and renews its lease on the
//! shared clock, and the open of host B must end with the busy error.
//!
//! With host A halted, a takeover that does not wait for `expire` gives the
//! same data as a correct one, so a data check cannot see that bug. Here A is
//! live: a correct open of B sees the renewal of A change the branch record
//! and ends as busy before `expire`. A takeover that does not wait (M1), or a
//! renewal that does not change the record (M2), lets B take the branch of a
//! live host, and this round sees it.
//!
//! The fault of A has no stop target (the after-op stop, never fired), so no
//! call of A halts. The commit timer of A has the default interval (longer
//! than the round), so only the renew thread changes the branch record while
//! B tries.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use slicefs_cli::mount::{self, StartArgs};
use slicefs_traits::metadata::MetadataStore;
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

use crate::fault::HostFault;
use crate::hosts::{self, HostA, HostB, Lines, BRANCH, EXPIRE, POLL, RENEW};
use crate::model::Op;
use crate::{ops, seeds, SETTLE_CAP, SLEEP_CAP};

/// The most ops of the load of the control round.
const LOAD_MOST: usize = 8;
/// The label of a renewal of the branch lease of A.
const RENEW_LABEL: &str = "lease-renew:values.swap:Branch";
/// The file that the load of A writes and fsyncs.
const LOADED: &str = "control-load.bin";
/// The file that A writes after the try of B.
const AFTER: &str = "after-b.bin";

/// What the control round saw. The asserts come after the teardown, so a red
/// assert (a mutation lets B take the branch of a live host) does not leave
/// threads of A or B on the clock.
pub struct Live {
    pub seed: u64,
    /// The ops of the load of A.
    pub ops: Vec<String>,
    /// The open of B: `Err` with its text, or `Ok` when B took the branch.
    pub open: Result<(), String>,
    /// The virtual time of the try of B.
    pub open_used: Duration,
    /// The renewals of A (swaps of the branch record by the renew thread)
    /// during the try of B.
    pub renewals: u64,
    /// The lines that the lease of B printed.
    pub lines: Vec<String>,
    /// The content store of A is failed after the try of B.
    pub a_failed: bool,
    /// The write, fsync and commit of A after the try of B.
    pub a_write: Result<(), String>,
    /// The stop of the fault of A, which must stay `None`.
    pub label: Option<String>,
    pub b_ended: bool,
    pub a_ended: bool,
    pub parked: usize,
    pub sleepers: usize,
    pub next_deadline: Option<Duration>,
    pub real: Duration,
}

impl Live {
    /// The text that ends each failure line of the round.
    pub fn replay(&self) -> String {
        format!("seed={:016x}; run it again: cargo test -p slicefs-cli --test crash_inproc -- --exact a_live_host_a_keeps_the_branch_busy_for_host_b --nocapture", self.seed)
    }

    pub fn print(&self) {
        eprintln!(
            "control: seed {:016x}; ops {:?}; open of B {:?} after {:?} of virtual time; renewals of A in the try {}; A failed {}; write of A {:?}; real time {:?}",
            self.seed, self.ops, self.open, self.open_used, self.renewals, self.a_failed, self.a_write, self.real
        );
        eprintln!("control: lines of B {:?}", self.lines);
    }
}

/// The renewals of A so far.
fn renewals(fault: &HostFault) -> u64 {
    fault.per_label().get(RENEW_LABEL).copied().unwrap_or(0)
}

/// The ops of the load: the first `LOAD_MOST` ops of `plan(seed)` with no
/// sync op, then a write of one more file and its fsync (one fsync in the
/// load, whatever the plan drew; a sync op does not change the tree, so the
/// ops stay valid without it).
fn load_ops(seed: u64) -> Vec<Op> {
    let mut ops: Vec<Op> = seeds::plan(seed).ops.into_iter().take(LOAD_MOST).filter(|op| !op.is_sync()).collect();
    let path = LOADED.to_string();
    ops.push(Op::Create(path.clone()));
    ops.push(Op::Write { path: path.clone(), off: 0, len: 64 * 1024, tag: crate::content::splitmix(seed ^ 0x10ad) });
    ops.push(Op::Fsync(path));
    ops
}

/// The write, fsync and commit of one more file on A.
fn write_more(a: &HostA, clock: &ManualClock, seed: u64) -> Result<(), String> {
    let path = AFTER.to_string();
    let after = [
        Op::Create(path.clone()),
        Op::Write { path: path.clone(), off: 0, len: 64 * 1024, tag: crate::content::splitmix(seed ^ 0xa7) },
        Op::Fsync(path),
    ];
    for op in &after {
        ops::exec_fs(&a.fs, op).map_err(|e| format!("{}: errno {e}", op.text()))?;
    }
    clock.drive(POLL, EXPIRE, || a.fs.meta().commit()).map(|_| ()).map_err(|e| format!("commit: {e}"))
}

/// The open of B, on its own journal folder `b_local`, inside `clock.drive`
/// for at most `EXPIRE * 3` of virtual time. It returns host B when the open
/// took the branch, the open result, and the virtual time of the try.
fn try_b(clock: &Arc<ManualClock>, store: &Path, b_local: &Path, lines: &Lines) -> (Option<HostB>, Result<(), String>, Duration) {
    let app = hosts::app(clock, 0xb2, None);
    let args = StartArgs { local_dir: Some(b_local.to_path_buf()), lease: lines.setup(), ..StartArgs::default() };
    let t0 = clock.now();
    let got = clock.drive(POLL, EXPIRE * 3, || mount::start(&app, store, &args, None));
    let used = clock.now() - t0;
    match got {
        Ok(started) => (Some(HostB { app, started }), Ok(()), used),
        Err(e) => (None, Err(e.to_string()), used),
    }
}

/// The control round of `seed`: host A is live (its fault has no stop
/// target), makes a short load with one fsync, and renews its lease; host B
/// tries to open the branch; then A moves past one renew period, and writes,
/// fsyncs and commits one more file. Both hosts are stopped at the end; no
/// call was halted.
pub fn live_round(seed: u64) -> Live {
    let t0 = Instant::now();
    let clock = ManualClock::with_caps(SLEEP_CAP, SETTLE_CAP);
    let dir = TempDir::new().unwrap();
    let store = hosts::seeded(&clock, dir.path());
    let (a_local, b_local) = (dir.path().join("a-local"), dir.path().join("b-local"));

    let fault = HostFault::new(Arc::clone(&clock), POLL);
    let a = HostA::start(&clock, &store, &a_local, &fault);
    let load = load_ops(seed);
    for (k, op) in load.iter().enumerate() {
        if let Err(e) = ops::exec_fs(&a.fs, op) {
            // Stop A before the panic, so no thread of A is left on the clock.
            let ended = a.teardown(&clock);
            panic!("control: op {} {}: errno {e} (teardown ended {ended}); seed={seed:016x}", k + 1, op.text());
        }
    }

    let lines = Lines::default();
    let before = renewals(&fault);
    let (b, open, open_used) = try_b(&clock, &store, &b_local, &lines);
    let renewed = renewals(&fault) - before;
    // A lives on past one more renew period: it is still the writer.
    clock.advance(RENEW);
    let a_failed = a.fs.content().is_failed();
    let a_write = write_more(&a, &clock, seed);

    let b_ended = b.is_none_or(|b| b.teardown(&clock));
    let label = fault.label().map(str::to_string);
    let a_ended = a.teardown(&clock);
    Live {
        seed,
        ops: load.iter().map(Op::text).collect(),
        open,
        open_used,
        renewals: renewed,
        lines: lines.all(),
        a_failed,
        a_write,
        label,
        b_ended,
        a_ended,
        parked: fault.parked(),
        sleepers: clock.sleepers(),
        next_deadline: clock.next_deadline(),
        real: t0.elapsed(),
    }
}

/// The asserts of the control round (D-10): B got the busy error before
/// `expire` of virtual time, at least one renewal of A came in the try, A is
/// still the writer, and no thread is left.
pub fn assert_kept(live: &Live) {
    let why = live.replay();
    let busy = slicefs_cli::lease::busy_text(BRANCH);
    match &live.open {
        Ok(()) => panic!("control FAIL: B took the branch of a live host A after {:?} of virtual time (expire {EXPIRE:?}); {why}", live.open_used),
        Err(e) => assert_eq!(e, &busy, "control FAIL: the open of B gave another error; {why}"),
    }
    assert!(live.open_used < EXPIRE, "control FAIL: the busy open of B took {:?} of virtual time, not less than expire {EXPIRE:?}; {why}", live.open_used);
    assert!(live.renewals >= 1, "control FAIL: no renewal of A changed the branch record while B tried ({:?} of virtual time); {why}", live.open_used);
    assert!(!live.a_failed, "control FAIL: the content store of A failed after the try of B; {why}");
    live.a_write.as_ref().unwrap_or_else(|e| panic!("control FAIL: A could not write after the try of B: {e}; {why}"));
    assert_eq!(live.label, None, "control FAIL: the fault of A fired; {why}");
    assert!(live.b_ended, "control FAIL: the stop helper of host B did not end cleanly; {why}");
    assert!(live.a_ended, "control FAIL: the stop helper of host A did not end cleanly; {why}");
    assert_eq!(live.parked, 0, "control FAIL: a thread of host A is halted; {why}");
    assert_eq!(live.sleepers, 0, "control FAIL: a thread still sleeps on the clock; {why}");
    assert_eq!(live.next_deadline, None, "control FAIL: a thread still waits on the clock; {why}");
}
