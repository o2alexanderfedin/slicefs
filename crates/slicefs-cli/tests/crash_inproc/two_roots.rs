//! Two writers of one crashed `App` (MULTI-04, plan 61-04).
//!
//! Host A has two mount-lite roots, the branches `crash` and `crash-b`, on one
//! `App` and one fault: one halt stops both. This is not a store process: it
//! has no `StoreHost`, no join, no shared sibling set and no shared collector
//! (IN-06 of the Phase 61 review). The replay of a joined root after a crash
//! of a real store process is in `multi-mount.sh` step 6 (Linux).
//! Each root writes its own files (some fsynced, none committed) with its own
//! model journal. After the halt the disk of A moves to host B, which mounts
//! each root in turn with the real `mount::start`: each root replays its own
//! write log only, and its tree passes the check of its own journal. With
//! `gc_between`, a GC runs on host B after the mount of `crash-b` and before
//! the mount of `crash` (R6, Pitfall 2).
//!
//! The facts come before the teardown and the asserts after it, so a red
//! assert does not leave host A halted.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use slicefs_cli::gc::{gc_report, GcOptions};
use storage_engine::ManualClock;
use tempfile::TempDir;

use crate::fault::HostFault;
use crate::hosts::{self, HostA, HostB, Lines, COMMIT_INTERVAL, LIMIT, POLL};
use crate::journal::{self, Journal};
use crate::model::Op;
use crate::{content, oracle, ops, SETTLE_CAP, SLEEP_CAP};

/// The branch of the second root of host A.
pub const BRANCH_B: &str = "crash-b";
/// The seeds of the two-root tests: one round each.
pub const SEEDS: [u64; 4] = [0x6104_0000_0000_0001, 0x6104_0000_0000_0002, 0x6104_0000_0000_0003, 0x6104_0000_0000_0004];

/// One root of host A: its branch and the folder number of its files (the
/// files of a root are in the folder `d<n>`, which the other root has not).
#[derive(Clone, Copy)]
struct Root {
    branch: &'static str,
    n: u64,
}

const ROOT_A: Root = Root { branch: hosts::BRANCH, n: 1 };
const ROOT_B: Root = Root { branch: BRANCH_B, n: 7 };

/// The tag of write `i` of root `n` of a seed.
fn tag(seed: u64, n: u64, i: u64) -> u64 {
    content::splitmix(seed ^ (n << 8) ^ i)
}

/// The fixed load of a root: two files in `d<n>`, each written and fsynced,
/// then one more write with no fsync. No commit.
fn root_ops(seed: u64, n: u64) -> Vec<Op> {
    let d = format!("d{n}");
    let (f, g) = (format!("{d}/f{}", n + 1), format!("{d}/f{}", n + 2));
    vec![
        Op::Mkdir(d),
        Op::Create(f.clone()),
        Op::Write { path: f.clone(), off: 0, len: 200_000 + (seed % 7) * 10_000, tag: tag(seed, n, 1) },
        Op::Fsync(f.clone()),
        Op::Create(g.clone()),
        Op::Write { path: g.clone(), off: 0, len: 60_000, tag: tag(seed, n, 2) },
        Op::Fsync(g),
        Op::Write { path: f, off: 100_000, len: 40_000, tag: tag(seed, n, 3) },
    ]
}

/// Run `ops` on the root `a` with the model journal records in `path` (S
/// before an op, D after it, F after an fsync).
fn load(a: &HostA, seed: u64, ops: &[Op], path: &Path) {
    // No sync: the round stops no system (#490).
    let mut w = journal::Writer::create_with(path, 0, seed, "none", false).unwrap();
    for (i, op) in ops.iter().enumerate() {
        let k = i as u64 + 1;
        w.start(k, op).unwrap();
        ops::exec_fs(&a.fs, op).unwrap_or_else(|e| panic!("op {k} {}: errno {e}", op.text()));
        w.done(k).unwrap();
        if op.is_sync() {
            w.fsynced(k).unwrap();
        }
    }
}

/// What host B saw at the mount of one root.
pub struct Mounted {
    pub branch: &'static str,
    /// The virtual time of the open.
    pub open_used: Duration,
    /// The lines of the start.
    pub said: Vec<String>,
    /// The check of the tree against the journal of this root.
    pub checked: Result<(), String>,
    /// True when the folder of the other root is in the tree.
    pub foreign: bool,
    pub ended: bool,
}

/// What a two-root round saw.
pub struct TwoSeen {
    pub seed: u64,
    pub mounts: Vec<Mounted>,
    /// The report of the GC between the mount of `crash-b` and of `crash`.
    pub gc: Option<Result<String, String>>,
    /// The status, bad objects and corrupted roots of a scrub after the round.
    pub scrub: Option<Result<(String, u64, usize), String>>,
    pub a_ended: Vec<bool>,
    pub parked: usize,
    pub sleepers: usize,
    pub next_deadline: Option<Duration>,
}

/// Mount `root` on host B, check its tree against `journal`, and stop it.
fn mount_and_check(clock: &Arc<ManualClock>, store: &Path, b_local: &Path, seed: u64, root: Root, other: Root, journal: &Journal) -> Mounted {
    let lines = Lines::default();
    let (b, open_used, said) = HostB::start_root(clock, store, b_local, &lines, root.branch);
    let label = format!("two-roots:{}", root.branch);
    let stop = oracle::Stop { seed, kind: "two-roots", visit: journal.hi(), label: &label };
    let checked = oracle::check_tree(&b.started.fs, journal, &stop).map(|_| ());
    let foreign = b.started.fs.test_lookup(1, &format!("d{}", other.n)).is_ok();
    let ended = b.teardown(clock);
    Mounted { branch: root.branch, open_used, said, checked, foreign, ended }
}

/// Run one two-root round of `seed`; with `gc_between`, a GC on host B
/// between the mount of `crash-b` and the mount of `crash`.
pub fn round(seed: u64, gc_between: bool) -> TwoSeen {
    let clock = ManualClock::with_caps(SLEEP_CAP, SETTLE_CAP);
    let dir = TempDir::new().unwrap();
    let store = hosts::seeded(&clock, dir.path());
    slicefs_cli::roots::clone(&hosts::app(&clock, 0x5e, None), &store, "base", Some(BRANCH_B), metadata::names::RefKind::Branch, false).unwrap();
    let (a_local, b_local) = (dir.path().join("a-local"), dir.path().join("b-local"));

    // Host A: two roots on one App and one fault.
    let fault = HostFault::new(Arc::clone(&clock), POLL);
    let app_a = hosts::app(&clock, 0xa1, Some(&fault));
    let roots = [ROOT_A, ROOT_B];
    let hosts_a: Vec<HostA> = roots.iter().map(|r| HostA::start_on(app_a.clone(), &store, &a_local, &fault, r.branch, COMMIT_INTERVAL)).collect();
    let mut journals = Vec::new();
    for (a, r) in hosts_a.iter().zip(roots) {
        let path = dir.path().join(format!("journal-{}.txt", r.branch));
        load(a, seed, &root_ops(seed, r.n), &path);
        journals.push(journal::parse(&std::fs::read_to_string(&path).unwrap()).unwrap());
    }
    // The crash of host A: one halt stops both roots.
    fault.fire("two-roots");
    clock.advance(Duration::ZERO);
    let app_b = hosts::app(&clock, 0xb2, None);
    hosts::copy_journal(&app_a, &app_b, &store, &a_local, &b_local);

    let mut seen = TwoSeen { seed, mounts: Vec::new(), gc: None, scrub: None, a_ended: Vec::new(), parked: 0, sleepers: 0, next_deadline: None };
    // Host B mounts crash-b first; with gc_between a GC runs while it is
    // mounted, until it is idle; then host B mounts crash.
    if gc_between {
        let lines = Lines::default();
        let (b, open_used, said) = HostB::start_root(&clock, &store, &b_local, &lines, ROOT_B.branch);
        let label = format!("two-roots:{}", ROOT_B.branch);
        let stop = oracle::Stop { seed, kind: "two-roots", visit: journals[1].hi(), label: &label };
        let checked = oracle::check_tree(&b.started.fs, &journals[1], &stop).map(|_| ());
        let foreign = b.started.fs.test_lookup(1, &format!("d{}", ROOT_A.n)).is_ok();
        seen.gc = Some(clock.drive(POLL, LIMIT, || gc_report(&b.app, &store, &GcOptions::default())).map_err(|e| e.to_string()));
        let ended = b.teardown(&clock);
        seen.mounts.push(Mounted { branch: ROOT_B.branch, open_used, said, checked, foreign, ended });
    } else {
        seen.mounts.push(mount_and_check(&clock, &store, &b_local, seed, ROOT_B, ROOT_A, &journals[1]));
    }
    seen.mounts.push(mount_and_check(&clock, &store, &b_local, seed, ROOT_A, ROOT_B, &journals[0]));
    if gc_between {
        seen.scrub = Some(
            clock
                .drive(POLL, LIMIT, || slicefs_cli::scrub::scrub(&app_b, &store, false))
                .map(|r| (r.status, r.bad_objects, r.corrupted_roots))
                .map_err(|e| e.to_string()),
        );
    }
    drop(app_b);
    drop(app_a);
    for a in hosts_a {
        seen.a_ended.push(a.teardown(&clock));
    }
    seen.parked = fault.parked();
    seen.sleepers = clock.sleepers();
    seen.next_deadline = clock.next_deadline();
    seen
}

/// The sum of the leases that the rounds of a GC report ended.
fn expired(report: &str) -> u64 {
    report
        .lines()
        .filter_map(|l| l.split("; ").find_map(|p| p.strip_prefix("expired ")))
        .filter_map(|n| n.parse::<u64>().ok())
        .sum()
}

impl TwoSeen {
    /// Print the facts of the round (`--nocapture`).
    pub fn print(&self, name: &str) {
        for m in &self.mounts {
            let replayed: Vec<&String> = m.said.iter().filter(|l| l.starts_with("Replayed ")).collect();
            eprintln!("{name} seed {:016x}: mount of {} after {:?} of virtual time; {replayed:?}; check {:?}", self.seed, m.branch, m.open_used, m.checked);
        }
        if let Some(gc) = &self.gc {
            eprintln!("{name} seed {:016x}: gc {gc:?}", self.seed);
        }
        if let Some(scrub) = &self.scrub {
            eprintln!("{name} seed {:016x}: scrub {scrub:?}", self.seed);
        }
    }

    /// Each root replayed its own write log only, and its tree passed the
    /// check of its own journal; with the GC, the GC ended the dead lease of
    /// `crash` and scrub is clean; no thread is left.
    pub fn assert_own_logs(&self) {
        let seed = self.seed;
        assert_eq!(self.mounts.len(), 2, "seed {seed:016x}: two mounts");
        for m in &self.mounts {
            let other = if m.branch == ROOT_A.branch { ROOT_B.branch } else { ROOT_A.branch };
            let replayed: Vec<&String> = m.said.iter().filter(|l| l.starts_with("Replayed ")).collect();
            assert_eq!(replayed.len(), 1, "seed {seed:016x}, {}: one Replayed line: {:?}", m.branch, m.said);
            assert!(replayed[0].contains(&format!("of the branch {} (", m.branch)), "seed {seed:016x}: the Replayed line of {} names it: {replayed:?}", m.branch);
            assert!(!m.said.iter().any(|l| l.contains(&format!("of the branch {other} ("))), "seed {seed:016x}: the mount of {} replayed the log of {other}: {:?}", m.branch, m.said);
            m.checked.as_ref().unwrap_or_else(|e| panic!("seed {seed:016x}, {}: {e}", m.branch));
            assert!(!m.foreign, "seed {seed:016x}: the tree of {} has the folder of {other}", m.branch);
            assert!(m.ended, "seed {seed:016x}: the stop of host B on {} did not end cleanly", m.branch);
        }
        if let Some(gc) = &self.gc {
            let report = gc.as_ref().unwrap_or_else(|e| panic!("seed {seed:016x}: gc on host B: {e}"));
            assert!(report.lines().any(|l| l.starts_with("gc: freed ")), "seed {seed:016x}: {report}");
            assert!(expired(report) >= 1, "seed {seed:016x}: the GC ended the dead lease of {}: {report}", ROOT_A.branch);
        }
        if let Some(scrub) = &self.scrub {
            let (status, bad, corrupted) = scrub.as_ref().unwrap_or_else(|e| panic!("seed {seed:016x}: scrub: {e}"));
            assert_eq!((status.as_str(), *bad, *corrupted), ("clean", 0, 0), "seed {seed:016x}: scrub");
        }
        assert!(self.a_ended.iter().all(|e| *e), "seed {seed:016x}: a stop helper of host A did not end cleanly");
        assert_eq!(self.parked, 0, "seed {seed:016x}: a thread of host A is still halted");
        assert_eq!(self.sleepers, 0, "seed {seed:016x}: a thread still sleeps on the clock");
        assert_eq!(self.next_deadline, None, "seed {seed:016x}: a thread still waits on the clock");
    }
}
