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

mod fault;
mod hosts;
mod ops;
mod oracle;

use std::sync::{mpsc, Arc};
use std::time::Duration;

use slicefs_cli::gc::{gc_report, GcOptions};
use storage_engine::ManualClock;
use tempfile::TempDir;

use crate::fault::HostFault;
use crate::hosts::{HostA, HostB, Lines, EXPIRE, LIMIT, POLL};
use crate::model::Op;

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

/// Run `ops` on host A on the load thread, with the model journal records
/// (S before an op, D after it, F after an fsync) in `journal`; after the
/// last op, stop host A (`after-op:<k>`). It returns k.
fn run_load(a: &HostA, ops: Vec<Op>, journal: &std::path::Path) -> u64 {
    let (fs, fault, path) = (Arc::clone(&a.fs), Arc::clone(&a.fault), journal.to_path_buf());
    let load = std::thread::Builder::new()
        .name(LOAD.into())
        .spawn(move || {
            let mut w = journal::Writer::create(&path, 0, SEED, "none").unwrap();
            let mut k = 0;
            for op in &ops {
                k += 1;
                w.start(k, op).unwrap();
                ops::exec_fs(&fs, op).unwrap_or_else(|e| panic!("op {k} {}: errno {e}", op.text()));
                w.done(k).unwrap();
                if op.is_sync() {
                    w.fsynced(k).unwrap();
                }
            }
            fault.fire(&format!("after-op:{k}"));
            k
        })
        .unwrap();
    // The load waits on no clock: a join under the watchdog.
    load.join().expect("the load thread of host A")
}

/// The bytes `[off, off + len)` of `path` on `fs`, or the errno.
fn read_range(fs: &slicefs_cli::filesystem::SliceFsFilesystem, path: &str, off: u64, len: u64) -> Result<Vec<u8>, i32> {
    let mut ino = 1;
    for part in path.split('/') {
        ino = fs.test_lookup(ino, part)?.0;
    }
    fs.test_read(ino, off, len as u32)
}

/// One round with an after-op stop. Host A halts after its last op and keeps
/// its lease; host B takes the branch only after `expire` of virtual time,
/// replays the write log of A, collects, and its tree passes the check.
#[test]
fn a_halted_host_a_is_taken_over_by_host_b() {
    let _dog = watchdog("a_halted_host_a_is_taken_over_by_host_b", WATCHDOG);
    let clock = ManualClock::with_caps(SLEEP_CAP, SETTLE_CAP);
    let dir = TempDir::new().unwrap();
    let store = hosts::seeded(&clock, dir.path());
    let (a_local, b_local) = (dir.path().join("a-local"), dir.path().join("b-local"));

    let fault = HostFault::new(Arc::clone(&clock), POLL);
    let a = HostA::start(&clock, &store, &a_local, &fault);
    let ops = tracer_ops(SEED);
    let journal_path = dir.path().join("journal.txt");
    let k = run_load(&a, ops.clone(), &journal_path);
    let visits = fault.visits();
    // Settle the loops of A (the clock does not move), then the disk of A
    // moves to B.
    clock.advance(Duration::ZERO);
    let lines = Lines::default();
    let app_b = hosts::app(&clock, 0xb2, None);
    hosts::copy_journal(&a.app, &app_b, &store, &a_local, &b_local);
    drop(app_b);

    let (b, open_used) = HostB::start(&clock, &store, &b_local, &lines);
    let report = clock.drive(POLL, LIMIT, || gc_report(&b.app, &store, &GcOptions::default())).map_err(|e| e.to_string());
    // The second write (inside the fsync) as B reads it.
    let Op::Write { off, len, tag, .. } = ops[3] else { unreachable!() };
    let synced = read_range(&b.started.fs, "d1/f2", off, len);
    let journal = journal::parse(&std::fs::read_to_string(&journal_path).unwrap()).unwrap();
    let label = fault.label().unwrap_or("none").to_string();
    let stop = oracle::Stop { seed: SEED, kind: "after-op", visit: k, label: &label };
    let checked = oracle::check_tree(&b.started.fs, &journal, &stop);
    let halted = fault.halted();
    eprintln!("round: visits {visits}; stop {label}; halted {halted:?}; B open after {open_used:?} of virtual time");
    eprintln!("round: lease lines {:?}", lines.all());
    eprintln!("round: gc {report:?}");
    eprintln!("round: check {:?}", checked.as_ref().map(|o| o.lines(journal.proc)));

    let b_ended = b.teardown(&clock);
    let a_ended = a.teardown(&clock);

    assert!(open_used >= EXPIRE, "B took the branch after {open_used:?} of virtual time (expire {EXPIRE:?})");
    assert!(lines.with("waiting") > 0, "no waiting line: {:?}", lines.all());
    let report = report.expect("gc on B");
    assert!(report.lines().any(|l| l.starts_with("gc: freed ")), "{report}");
    assert!(journal.lo > 0, "the model journal has no F record");
    let mut want = vec![0u8; len as usize];
    content::fill(tag, off, &mut want);
    assert!(synced.expect("read of the fsynced write on B") == want, "the fsynced write reads back other bytes on B");
    checked.unwrap_or_else(|e| panic!("{e}"));
    // The teardown leaves no thread: each stop helper ended, and no thread
    // of A or B waits on the clock.
    assert!(b_ended, "the stop helper of host B did not end cleanly");
    assert!(a_ended, "the stop helper of host A did not end cleanly");
    assert_eq!(fault.parked(), 0, "a thread of host A is still halted");
    assert_eq!(clock.sleepers(), 0, "a thread still sleeps on the clock");
    assert_eq!(clock.next_deadline(), None, "a thread still waits on the clock");
}
