//! SC4 (REL-03, D-19, plan 71-10): a whole-commit retry after a made cut
//! loses no acknowledged data and leaves no damaged commit.
//!
//! Host A writes files, fsyncs them, and keeps one file open with bytes
//! that are only in RAM (overlay extents). The load then makes one commit of
//! the branch on a thread with the name of the commit thread, as `root
//! commit` makes it (`commit_timer::commit_retrying`, head lock held). The
//! commit timer of host A does not fire in the round (`COMMIT_INTERVAL`).
//!
//! The busy store is a real stall of the engine. When the first try has
//! made its cut (`Pause::CommitGateReleased`, on the commit thread), the
//! pack writes of host A go into the hold of the fault (`hold_packs`), and
//! two helper threads put objects until both upload slots hold a held
//! write. One held write goes on (`let_one`): the store makes progress in
//! the first try (research P11). Then the finish of the first try waits in
//! a slot wait of the engine and ends busy at the stall limit, and the
//! retry pauses. In the pause the round stops the helpers and ends the
//! hold. The retry runs a second whole commit, with a second cut. Each cut
//! logs the RAM-only bytes again into a new generation of the write log;
//! the load writes one overlapping write before the second cut and one
//! after it, so the order of the generations shows in the content.
//!
//! The stop of a round fires at the n-th call of a class (a pack write or
//! the branch swap of the commit thread) of the finish of the second try:
//! the fault counts from the second made cut (`arm`). Host B takes over
//! after `expire`, replays, and its tree passes the check of the journal of
//! the load: each acknowledged byte is there. The tree reads back, so the
//! head is a whole commit. A third mount (host B again, after its unmount)
//! starts with no error and passes the same check.
//!
//! The facts come before the teardown and the asserts after it, so a red
//! assert does not leave host A halted.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chunk_store::sync::Rank;
use slicefs_cli::commit_timer;
use slicefs_cli::filesystem::{DirtyConfig, Pause, SliceFsFilesystem};
use slicefs_cli::handlers::{self as h, CreateResult, EmptyResult, RetryOpts, WriteResult};
use slicefs_traits::metadata::MetaError;
use storage_engine::{Clock, ManualClock, Tuning};
use tempfile::TempDir;

use crate::fault::{Class, FaultBackend, HostFault, StopAt, COMMIT_THREAD};
use crate::hosts::{self, HostA, HostB, Lines, COMMIT_INTERVAL, LIMIT, POLL};
use crate::journal::{self, Journal};
use crate::model::Op;
use crate::{content, oracle, ops, SETTLE_CAP, SLEEP_CAP};

/// The stall limit of host A (`mount.stall_limit`) and the engine stall of
/// its store (`Tuning::slot_stall`): a slot wait with no upload end ends
/// busy after it.
pub const STALL: Duration = Duration::from_secs(7);
/// The clock step of the round while the first try runs: well below the
/// first pause of the retry (`retry::PAUSE_MIN`, 50 ms), so the round ends
/// the hold while the retry pauses.
const LOOK: Duration = Duration::from_millis(10);
/// The most virtual time of the first try (the hook sleeps one `POLL`, the
/// finish waits `STALL`).
const FIRST_TRY: Duration = Duration::from_secs(3 * 7);
/// The real-time bound of an event that the round waits for.
const EVENT: Duration = Duration::from_secs(60);
/// The bytes of one object of a helper (an ordinary pack, as a tree node).
const HELPER_OBJECT: usize = 4 << 10;
/// The start of the thread names of the helpers.
const HELPER: &str = "commit-retry-helper-";
/// The name of the threads that make the writes of the load in a hook.
const LOAD: &str = "host-a-load";

/// The idle time and the most age of dirty data of host A, in seconds: far
/// longer than a round, so the flusher does not write the open file.
const DIRTY_HOLD: u64 = 24 * 60 * 60;

/// The seed of `commit_retry_after_a_made_cut_loses_no_acknowledged_data`.
pub const SEED: u64 = 0x7110_0000_0000_0001;

/// The small files that the load makes between the two cuts (in the folder
/// `d3`): the second cut has more new tree nodes than the first, so the
/// finish of the second try writes more than one pack.
const SMALL_FILES: u64 = 24;

/// The ops of the load between the two cuts, before the write of `KEPT`.
fn between_ops(seed: u64) -> Vec<Op> {
    let mut v = vec![Op::Mkdir("d3".into())];
    for i in 0..SMALL_FILES {
        let p = format!("d3/s{i}");
        v.push(Op::Create(p.clone()));
        v.push(Op::Write { path: p, off: 0, len: 3_000 + i * 100, tag: tag(seed, 100 + i) });
    }
    v
}

/// The open file of the load: its bytes past the fsync are only in RAM.
const KEPT: &str = "d1/f2";

/// The tag of write `i` of a seed.
fn tag(seed: u64, i: u64) -> u64 {
    content::splitmix(seed ^ (0x71 << 16) ^ i)
}

/// The writes of the open file: before the commit (an overlay extent after
/// the fsync), between the two cuts, and after the second cut. Each
/// overlaps the one before it.
fn kept_writes(seed: u64) -> [Op; 4] {
    let w = |off: u64, len: u64, i: u64| Op::Write { path: KEPT.into(), off, len, tag: tag(seed, i) };
    [w(0, 160_000, 3), w(40_000, 40_000, 4), w(60_000, 40_000, 5), w(70_000, 20_000, 6)]
}

/// The model journal of the load and the open handle of `KEPT`. The ops of
/// the hooks come through it too, so the journal keeps one order.
struct Load {
    w: Mutex<journal::Writer>,
    k: AtomicU64,
    ino: AtomicU64,
    fh: AtomicU64,
}

impl Load {
    fn new(path: &Path, seed: u64) -> Arc<Load> {
        // No sync: the round stops no system (#490).
        let w = journal::Writer::create_with(path, 0, seed, "none", false).unwrap();
        Arc::new(Load { w: Mutex::new(w), k: AtomicU64::new(0), ino: AtomicU64::new(0), fh: AtomicU64::new(0) })
    }

    /// Run `op` with `run`, with its S and D records (and F for a sync).
    fn op(&self, op: &Op, run: impl FnOnce() -> Result<(), i32>) {
        let mut w = self.w.lock().unwrap_or_else(PoisonError::into_inner);
        let k = self.k.fetch_add(1, Ordering::SeqCst) + 1;
        w.start(k, op).unwrap();
        run().unwrap_or_else(|e| panic!("op {k} {}: errno {e}", op.text()));
        w.done(k).unwrap();
        if op.is_sync() {
            w.fsynced(k).unwrap();
        }
    }

    /// Create `KEPT` and keep its handle open.
    fn create_kept(&self, fs: &SliceFsFilesystem) {
        self.op(&Op::Create(KEPT.into()), || {
            let dir = fs.test_lookup(1, "d1")?.0;
            match h::handle_create(fs, dir, "f2", 0o100_644, 0o022, 501, 20, libc::O_RDWR) {
                CreateResult::Ok(ino, fh, _) => {
                    self.ino.store(ino, Ordering::SeqCst);
                    self.fh.store(fh, Ordering::SeqCst);
                    Ok(())
                }
                CreateResult::Error(e) => Err(e),
            }
        });
    }

    /// Write `op` (a write of `KEPT`) on the open handle.
    fn write_kept(&self, fs: &SliceFsFilesystem, op: &Op) {
        let Op::Write { off, len, tag, .. } = *op else { panic!("not a write: {}", op.text()) };
        self.op(op, || {
            let mut buf = vec![0u8; len as usize];
            content::fill(tag, off, &mut buf);
            match h::handle_write_flags(fs, self.fh.load(Ordering::SeqCst), off, &buf, 0) {
                WriteResult::Ok(n) if u64::from(n) == len => Ok(()),
                WriteResult::Ok(_) => Err(libc::EIO),
                WriteResult::Error(e) => Err(e),
            }
        });
    }

    /// Sync the write log (`fsyncdir`, the sync of a folder): each op before
    /// it is acknowledged, also the bytes that are only in RAM.
    fn sync_log(&self, fs: &SliceFsFilesystem) {
        let op = Op::Fsyncdir(".".into());
        self.op(&op, || ops::exec_fs(fs, &op));
    }

    /// Fsync `KEPT` on the open handle.
    fn fsync_kept(&self, fs: &SliceFsFilesystem) {
        self.op(&Op::Fsync(KEPT.into()), || match h::handle_fsync(fs, self.ino.load(Ordering::SeqCst), self.fh.load(Ordering::SeqCst)) {
            EmptyResult::Ok => Ok(()),
            EmptyResult::Error(e) => Err(e),
        });
    }
}

/// Wait in real time until `cond` is true; false at `EVENT`.
fn until(cond: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !cond() {
        if start.elapsed() > EVENT {
            return false;
        }
        // real time: event poll: a state that another thread of the round makes true
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// `advance(step)` until `cond` is true; false when `limit` of virtual time
/// passed first.
fn advance_while_not(clock: &ManualClock, step: Duration, limit: Duration, cond: impl Fn() -> bool) -> bool {
    let start = clock.now();
    while !cond() {
        if clock.now() - start >= limit {
            return false;
        }
        clock.advance(step);
    }
    true
}

/// After the end of the hold: `advance(LOOK)` until no write is in the hold,
/// and after each step wait in real time until each pack write is in the
/// hold or ended and counted (`HostFault::writes_settled`), or the stop
/// fired. False when a
/// write does not settle in `EVENT` or the hold does not empty in `FIRST_TRY`.
fn free_held_writes(clock: &ManualClock, fs: &SliceFsFilesystem, fault: &HostFault) -> bool {
    let start = clock.now();
    loop {
        // A stop in the second try ends the free: each later call halts.
        if !until(|| fault.label().is_some() || fault.writes_settled(fs.content().progress())) {
            return false;
        }
        if fault.label().is_some() || fault.held() == 0 {
            return true;
        }
        if clock.now() - start >= FIRST_TRY {
            return false;
        }
        clock.advance(LOOK);
    }
}

/// The two helper threads that hold the upload slots of host A.
struct Helpers {
    stop: Arc<AtomicBool>,
    ended: Arc<AtomicUsize>,
    threads: Vec<JoinHandle<()>>,
}

impl Helpers {
    /// Two threads that put objects into the store of `fs` until `stop`.
    /// Each helper has a clock track: the clock moves only while each
    /// helper waits on the clock (in the hold, or in a slot wait), not
    /// while it writes off the clock after the hold (#851).
    fn start(fs: &Arc<SliceFsFilesystem>, clock: &Arc<ManualClock>, seed: u64) -> Helpers {
        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicUsize::new(0));
        let threads = (0..2u64)
            .map(|i| {
                let (fs, clock, stop, ended) = (Arc::clone(fs), Arc::clone(clock), Arc::clone(&stop), Arc::clone(&ended));
                std::thread::Builder::new()
                    .name(format!("{HELPER}{i}"))
                    .spawn(move || {
                        let track = clock.track("a helper of the busy store");
                        let mut n = 0u64;
                        let mut buf = vec![0u8; HELPER_OBJECT];
                        while !stop.load(Ordering::SeqCst) {
                            content::fill(tag(seed, 1000 + (i << 32) + n), 0, &mut buf);
                            // An error is a busy store or a crashed host: the loop looks at `stop`.
                            let _ = fs.content().put(&buf);
                            n += 1;
                        }
                        drop(track);
                        ended.fetch_add(1, Ordering::SeqCst);
                    })
                    .unwrap()
            })
            .collect();
        Helpers { stop, ended, threads }
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst) == self.threads.len()
    }

    fn join(self) -> bool {
        self.threads.into_iter().all(|t| t.join().is_ok())
    }
}

/// What the pause hook of the round saw (on the commit thread).
#[derive(Default)]
struct Hooked {
    /// `Pause::CommitGateWait` points: one for each try past its pre-gate sync.
    gate_waits: AtomicUsize,
    /// `Pause::CommitGateReleased` points: one for each made cut.
    made: AtomicUsize,
    /// The relog bytes of each made cut, in order.
    relogs: Mutex<Vec<u64>>,
    /// The number of the head commit of host A at the first gate wait.
    head_at_first_wait: Mutex<Option<u64>>,
    /// `busy.slot_wait` when the hook had made the store busy.
    slot_wait_armed: AtomicU64,
    /// A fault of the rig in the hook (the helpers did not fill the slots, or
    /// the store made no progress at `let_one`).
    rig: Mutex<Vec<String>>,
    /// The visits of each label when the fault was armed (the second cut).
    at_arm: Mutex<Option<BTreeMap<String, u64>>>,
    /// The helpers that the hook started.
    helpers: Mutex<Option<Helpers>>,
    /// The threads of the held pack writes when the busy hook returned.
    held_at_return: Mutex<Vec<String>>,
}

impl Hooked {
    fn rig_fault(&self, why: String) {
        self.rig.lock().unwrap_or_else(PoisonError::into_inner).push(why);
    }
}

/// Run `f` on a thread named `LOAD` and wait (real time) for its end: a
/// write of the load from a hook of the commit thread, which holds ranked
/// locks that a write must not take after them.
fn on_load_thread(f: impl FnOnce() + Send + 'static) -> bool {
    let t = std::thread::Builder::new().name(LOAD.into()).spawn(f).unwrap();
    until(|| t.is_finished()) && t.join().is_ok()
}

/// The pause hook of the round on the file system of host A.
fn hook(fs: &Arc<SliceFsFilesystem>, clock: &Arc<ManualClock>, fault: &Arc<HostFault>, load: &Arc<Load>, seed: u64) -> Arc<Hooked> {
    let seen = Arc::new(Hooked::default());
    let (s, weak, clock, fault, load) = (Arc::clone(&seen), Arc::downgrade(fs), Arc::clone(clock), Arc::clone(fault), Arc::clone(load));
    let writes = kept_writes(seed);
    fs.test_set_pause_hook(Some(Arc::new(move |p| {
        let Some(fs) = weak.upgrade() else { return };
        match p {
            Pause::CommitGateWait => match s.gate_waits.fetch_add(1, Ordering::SeqCst) {
                0 => *s.head_at_first_wait.lock().unwrap() = fs.content().branch_head().map(|c| c.number),
                1 => {
                    // Between the two cuts: new small files, and a write that
                    // overlaps the RAM-only bytes.
                    let (fs, load, op, more) = (Arc::clone(&fs), Arc::clone(&load), writes[2].clone(), between_ops(seed));
                    if !on_load_thread(move || {
                        for op in more {
                            load.op(&op, || ops::exec_fs(&fs, &op));
                        }
                        load.write_kept(&fs, &op);
                        load.sync_log(&fs);
                    }) {
                        s.rig_fault("the write between the cuts did not end".into());
                    }
                }
                _ => {}
            },
            Pause::CommitGateReleased => {
                s.relogs.lock().unwrap().push(fs.test_last_relog_bytes());
                match s.made.fetch_add(1, Ordering::SeqCst) {
                    0 => make_busy(&s, &fs, &clock, &fault, seed),
                    1 => {
                        // After the second cut: a write into the newest generation.
                        let (fs2, load, op) = (Arc::clone(&fs), Arc::clone(&load), writes[3].clone());
                        if !on_load_thread(move || {
                            load.write_kept(&fs2, &op);
                            load.sync_log(&fs2);
                        }) {
                            s.rig_fault("the write after the second cut did not end".into());
                        }
                        *s.at_arm.lock().unwrap() = Some(fault.per_label());
                        fault.arm();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    })));
    seen
}

/// After the first cut, on the commit thread: hold the pack writes, fill
/// both upload slots with held writes of two helpers, let one write go on
/// (store progress in the first try), and return when the engine counted
/// its end and both slots hold a held write again. The finish of the first
/// try then waits in a slot wait of the engine (busy-store rig rule R3-B2).
fn make_busy(s: &Hooked, fs: &Arc<SliceFsFilesystem>, clock: &Arc<ManualClock>, fault: &HostFault, seed: u64) {
    fault.hold_packs(true);
    *s.helpers.lock().unwrap() = Some(Helpers::start(fs, clock, seed));
    let slots_held = || fault.held_on(HELPER) >= 2;
    if !until(slots_held) {
        s.rig_fault(format!("the helpers did not fill both upload slots (held {:?})", fault.held_threads()));
        return;
    }
    // The engine counts the end of an upload after the backend write
    // returned, off the clock (#851). First each earlier end (the pack of
    // the pre-gate sync) is counted, so the count below is of the one write
    // that `let_one` lets go.
    let counted = || fault.writes_settled(fs.content().progress());
    if !until(counted) {
        s.rig_fault(format!("the store progress {} is not the count of ended pack writes {}", fs.content().progress(), fault.ended_writes()));
        return;
    }
    let before = fault.ended_writes();
    fault.let_one();
    // One poll of the clock: the held writes wake, and one goes on. The
    // commit thread is a tracked loop, so the clock stays at this time after
    // the sleep until the hook returns.
    clock.sleep(POLL);
    if !until(|| fault.ended_writes() == before + 1 && counted() && slots_held()) {
        s.rig_fault(format!(
            "after let_one: ended pack writes {} (before {before}), progress {}, held {:?}",
            fault.ended_writes(),
            fs.content().progress(),
            fault.held_threads()
        ));
    }
    *s.held_at_return.lock().unwrap() = fault.held_threads();
    s.slot_wait_armed.store(fs.busy_counters().snapshot().slot_wait, Ordering::SeqCst);
}

/// The commit of the load: `root commit` on a mount (Plan 71-08), the head
/// lock held, the cut hands back at once (D-15).
fn commit_of_the_load(fs: &SliceFsFilesystem, head: &chunk_store::sync::MutexGuard<'_, ()>) -> Result<Option<metadata::store::CommitOutcome>, MetaError> {
    commit_timer::commit_retrying(fs, &fs.commit_gate(), None, head, Some(Duration::ZERO), RetryOpts { allow_ranks: &[Rank::Head], ..RetryOpts::default() })
}

/// The end of the commit of the load: `Ok(true)` for a made commit, else
/// the error text and whether it is `MetaError::Busy`.
type Committed = Result<bool, (String, bool)>;

/// What host B saw at one mount.
pub struct Mounted {
    pub open_used: Duration,
    pub checked: Result<(), String>,
    /// The model op `k` that the tree matched, and the window `[lo, hi]` of
    /// the check (`lo`: the last acknowledged op).
    pub window: Option<(u64, u64, u64)>,
    pub ended: bool,
}

/// What a round saw.
pub struct RetrySeen {
    pub seed: u64,
    /// The stop of the round: the class and the count after the second cut.
    pub stop: Option<(Class, u64)>,
    pub committed: Option<Committed>,
    pub gate_waits: usize,
    pub made: usize,
    pub relogs: Vec<u64>,
    pub head_before: Option<u64>,
    pub head_at_first_wait: Option<u64>,
    /// The slot waits that ended in the first try after the store was busy.
    pub first_slot_waits: u64,
    /// The virtual time of the first try (from the start of the commit).
    pub first_try_used: Duration,
    /// The visits of each label at the end of the first try.
    pub first_try_labels: BTreeMap<String, u64>,
    /// The threads of the held pack writes when the busy hook returned.
    pub held_at_return: Vec<String>,
    /// The busy tries of the retry.
    pub retries: u64,
    pub rig: Vec<String>,
    /// The visits of each label at the second cut, and at the end.
    pub at_arm: Option<BTreeMap<String, u64>>,
    pub at_end: BTreeMap<String, u64>,
    pub label: Option<String>,
    pub b: Option<Mounted>,
    pub third: Option<Mounted>,
    pub helpers_ended: bool,
    pub a_ended: bool,
    pub parked: usize,
    pub sleepers: usize,
    pub next_deadline: Option<Duration>,
}

impl RetrySeen {
    /// The visits of `class` in the finish of the second try (from the
    /// second cut to the end; the call of the stop counts).
    pub fn second_finish_visits(&self, class: Class) -> u64 {
        let Some(at_arm) = &self.at_arm else { return 0 };
        self.at_end
            .iter()
            .filter(|(label, _)| label_holds(class, label))
            .map(|(label, n)| n - at_arm.get(label).copied().unwrap_or(0))
            .sum()
    }

    /// Print the facts of the round (`--nocapture`).
    pub fn print(&self, name: &str) {
        eprintln!(
            "{name} seed {:016x} stop {:?}: commit {:?}; gate waits {}; cuts {}; relogs {:?}; busy tries {}; first-try slot waits {}; head {:?} -> {:?}; label {:?}; rig {:?}",
            self.seed, self.stop, self.committed, self.gate_waits, self.made, self.relogs, self.retries, self.first_slot_waits, self.head_before, self.head_at_first_wait, self.label, self.rig
        );
        eprintln!(
            "{name} seed {:016x}: first try {:?} of virtual time; held at the hook return {:?}; visits {:?}",
            self.seed, self.first_try_used, self.held_at_return, self.first_try_labels
        );
        eprintln!(
            "{name} seed {:016x}: second finish visits: pack writes {}, commit swaps {}",
            self.seed,
            self.second_finish_visits(Class::PackWrite),
            self.second_finish_visits(Class::CommitSwap)
        );
        for (what, m) in [("host B", &self.b), ("third mount", &self.third)] {
            if let Some(m) = m {
                eprintln!("{name} seed {:016x}: {what}: open after {:?}; check {:?}; k, lo, hi {:?}", self.seed, m.open_used, m.checked, m.window);
            }
        }
    }

    /// The asserts of SC4 (see the module doc).
    pub fn assert_sc4(&self) {
        let seed = self.seed;
        assert_eq!(self.rig, Vec::<String>::new(), "seed {seed:016x}: a rig fault");
        assert!(
            self.made >= 2,
            "seed {seed:016x}: no visit of a second try: the commit made {} cut(s) and gave {:?} (busy tries {})",
            self.made,
            self.committed,
            self.retries
        );
        assert_eq!(self.head_at_first_wait, self.head_before, "seed {seed:016x}: the head of the branch moved before the commit of the load");
        assert!(self.first_slot_waits >= 1, "seed {seed:016x}: the first try did not end in a slot wait of the engine");
        assert!(self.retries >= 1, "seed {seed:016x}: the retry counted no busy try");
        assert!(self.relogs.len() >= 2 && self.relogs.iter().all(|&n| n > 0), "seed {seed:016x}: each cut logs the RAM-only bytes again: {:?}", self.relogs);
        let label = self.label.as_deref().unwrap_or_else(|| panic!("seed {seed:016x}: the stop did not fire (commit {:?})", self.committed));
        match self.stop {
            Some((class, n)) => {
                assert!(self.at_arm.is_some(), "seed {seed:016x}: the stop fired before the second cut");
                let class_label = label.split_once(':').map_or("", |(_, rest)| rest);
                assert!(label_holds(class, label), "seed {seed:016x}: the stop {label} is not of the class {class:?} ({class_label})");
                assert!(label.starts_with(&format!("{COMMIT_THREAD}:")), "seed {seed:016x}: the stop {label} is not on the commit thread");
                assert!(n >= 1, "seed {seed:016x}: n counts from 1");
            }
            None => assert_eq!(self.committed, Some(Ok(true)), "seed {seed:016x}: with no stop the commit is made"),
        }
        for (what, m) in [("host B", &self.b), ("the third mount", &self.third)] {
            let m = m.as_ref().unwrap_or_else(|| panic!("seed {seed:016x}: {what} did not start"));
            m.checked.as_ref().unwrap_or_else(|e| panic!("seed {seed:016x}, {what}: {e}"));
            // The last op of the load is a sync of the log: each op is
            // acknowledged, so the check accepts only the whole load.
            assert!(m.window.is_some_and(|(_, lo, hi)| lo == hi), "seed {seed:016x}, {what}: not each op is acknowledged: k, lo, hi {:?}", m.window);
            assert!(m.ended, "seed {seed:016x}: the stop of {what} did not end cleanly");
        }
        assert!(self.helpers_ended, "seed {seed:016x}: a helper thread did not end");
        assert!(self.a_ended, "seed {seed:016x}: the stop helper of host A did not end cleanly");
        assert_eq!(self.parked, 0, "seed {seed:016x}: a thread of host A is still halted");
        assert_eq!(self.sleepers, 0, "seed {seed:016x}: a thread still sleeps on the clock");
        assert_eq!(self.next_deadline, None, "seed {seed:016x}: a thread still waits on the clock");
    }
}

/// True when the label `<thread>:<call>:<Space>` is of `class`.
fn label_holds(class: Class, label: &str) -> bool {
    let mut parts = label.rsplitn(3, ':');
    let (space, call, thread) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let space = (space == "Branch").then_some(storage::Space::Branch);
    class.holds(thread, call, space)
}

/// The `App` of host A: as `hosts::app`, with the stall limit `STALL` and
/// the slot tuning of a busy store (two upload slots, packs of four objects,
/// the engine stall `STALL`).
fn app_a(clock: &Arc<ManualClock>, fault: &Arc<HostFault>) -> slicefs::App {
    let config = slicefs::Config::builder().branch(hosts::BRANCH).mount_stall_limit(STALL.as_secs()).build().unwrap();
    let tuning = Tuning { seals_in_flight: 2, pack_objects: 4, slot_stall: STALL, ..hosts::tuning() };
    slicefs::App::builder(config)
        .file_sync(slicefs::FileSync::Skip)
        .tuning(tuning)
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .host_ids(storage_engine::HostIds::new(None, Some([0xa1; 16])))
        .backend(Arc::new(FaultBackend::new(Arc::clone(fault))))
        .build()
        .unwrap()
}

/// Mount the branch on host B (its journal folder `b_local`) and check its
/// tree against `journal`.
fn mount_and_check(clock: &Arc<ManualClock>, store: &Path, b_local: &Path, journal: &Journal, stop: &oracle::Stop<'_>) -> Mounted {
    let lines = Lines::default();
    let (b, open_used) = HostB::start(clock, store, b_local, &lines);
    let (checked, window) = match oracle::check_tree(&b.started.fs, journal, stop) {
        Ok((out, _)) => (Ok(()), Some((out.k, out.lo, out.hi))),
        Err(e) => (Err(e), None),
    };
    let ended = b.teardown(clock);
    Mounted { open_used, checked, window, ended }
}

/// Run one round of `seed`. `stop`: the stop fires at the n-th call of the
/// class after the second cut; `None`: no stop in the commit, and host A
/// stops after the commit ends.
pub fn round(seed: u64, stop: Option<(Class, u64)>) -> RetrySeen {
    let clock = ManualClock::with_caps(SLEEP_CAP, SETTLE_CAP);
    let dir = TempDir::new().unwrap();
    let store = hosts::seeded(&clock, dir.path());
    let (a_local, b_local) = (dir.path().join("a-local"), dir.path().join("b-local"));
    let at = stop.map_or(StopAt::Visit { class: Class::PackWrite, n: u64::MAX }, |(class, n)| StopAt::Visit { class, n });
    let fault = HostFault::with_stop(Arc::clone(&clock), POLL, at);
    fault.disarm();
    let a = HostA::start_on(app_a(&clock, &fault), &store, &a_local, &fault, hosts::BRANCH, COMMIT_INTERVAL);
    // The flusher does not rebase the open file in the round: its bytes past
    // the fsync stay only in RAM, so each cut logs them again.
    a.fs.set_dirty_config(&DirtyConfig { idle_secs: DIRTY_HOLD, expire_secs: DIRTY_HOLD, ..DirtyConfig::default() });
    let head_before = a.fs.content().branch_head().map(|c| c.number);

    // The load before the commit: f1 written and fsynced; f2 open, written,
    // fsynced, and with an overlay extent that is only in RAM.
    let journal_path = dir.path().join("journal.txt");
    let load = Load::new(&journal_path, seed);
    let f1 = "d1/f1".to_string();
    let before = [
        Op::Mkdir("d1".into()),
        Op::Create(f1.clone()),
        Op::Write { path: f1.clone(), off: 0, len: 200_000 + (seed % 7) * 10_000, tag: tag(seed, 1) },
        Op::Fsync(f1),
    ];
    for op in before {
        load.op(&op, || ops::exec_fs(&a.fs, &op));
    }
    let writes = kept_writes(seed);
    load.create_kept(&a.fs);
    load.write_kept(&a.fs, &writes[0]);
    load.fsync_kept(&a.fs);
    load.write_kept(&a.fs, &writes[1]);
    load.sync_log(&a.fs);

    let hooked = hook(&a.fs, &clock, &fault, &load, seed);
    let retries_before = a.fs.store_busy_retries();
    let committed: Arc<Mutex<Option<Committed>>> = Arc::new(Mutex::new(None));
    let (tracked_tx, tracked) = std::sync::mpsc::channel::<()>();
    let commit = {
        let (fs, clock, out) = (Arc::clone(&a.fs), Arc::clone(&clock), Arc::clone(&committed));
        std::thread::Builder::new()
            .name(COMMIT_THREAD.into())
            .spawn(move || {
                // A tracked loop: the clock moves only while it waits on the clock.
                let track = clock.track("the commit of the load");
                let _ = tracked_tx.send(());
                let head = fs.hold_head();
                let r = commit_of_the_load(&fs, &head);
                drop(head);
                *out.lock().unwrap() = Some(match r {
                    Ok(o) => Ok(o.is_some()),
                    Err(e) => Err((e.to_string(), matches!(e, MetaError::Busy { .. }))),
                });
                drop(track);
            })
            .unwrap()
    };
    // The clock moves only after the commit thread has its track: else the
    // round can move the clock past the whole first try before the commit
    // starts (seen once on Linux under the load of the whole binary).
    tracked.recv_timeout(EVENT).expect("the commit thread did not start");
    let done = || committed.lock().unwrap().is_some();

    // The first try: until the retry counted a busy try (it pauses now), or
    // the commit ended.
    let t0 = clock.now();
    if !advance_while_not(&clock, LOOK, FIRST_TRY, || done() || a.fs.store_busy_retries() != retries_before) {
        hooked.rig_fault(format!("the first try did not end in {FIRST_TRY:?} of virtual time (held {:?})", fault.held_threads()));
    }
    let first_try_used = clock.now() - t0;
    let first_try_labels = fault.per_label();
    let first_slot_waits = a.fs.busy_counters().snapshot().slot_wait.saturating_sub(hooked.slot_wait_armed.load(Ordering::SeqCst));
    // In the pause: the helpers stop and the hold ends.
    if let Some(helpers) = hooked.helpers.lock().unwrap().as_ref() {
        helpers.stop();
    }
    fault.hold_packs(false);
    // The held writes wake at their next clock poll and then write off the
    // clock. Move the clock in small steps, and after each step wait (clock
    // still) until each write that left the hold ended and the engine
    // counted it (#851): else the clock can pass the stall limit of the
    // pre-gate sync of the second try before the end is counted (seen once
    // on Linux: the retry gave up with no second cut).
    if !free_held_writes(&clock, &a.fs, &fault) {
        hooked.rig_fault(format!("the held writes did not end after the hold (held {:?})", fault.held_threads()));
    }
    // The second try: until the stop fired, or the commit ended.
    advance_while_not(&clock, POLL, LIMIT, || fault.label().is_some() || done());
    if stop.is_none() && fault.label().is_none() {
        fault.fire("after-commit");
    }
    let helpers = hooked.helpers.lock().unwrap().take();
    let helpers_ended = helpers.as_ref().is_none_or(|hs| advance_while_not(&clock, POLL, LIMIT, || hs.ended()));

    let mut seen = RetrySeen {
        seed,
        stop,
        committed: committed.lock().unwrap().clone(),
        gate_waits: hooked.gate_waits.load(Ordering::SeqCst),
        made: hooked.made.load(Ordering::SeqCst),
        relogs: hooked.relogs.lock().unwrap().clone(),
        head_before,
        head_at_first_wait: *hooked.head_at_first_wait.lock().unwrap(),
        first_slot_waits,
        first_try_used,
        first_try_labels,
        held_at_return: hooked.held_at_return.lock().unwrap().clone(),
        retries: a.fs.store_busy_retries() - retries_before,
        rig: hooked.rig.lock().unwrap().clone(),
        at_arm: hooked.at_arm.lock().unwrap().clone(),
        at_end: fault.per_label(),
        label: fault.label().map(str::to_string),
        b: None,
        third: None,
        helpers_ended,
        a_ended: false,
        parked: 0,
        sleepers: 0,
        next_deadline: None,
    };
    if seen.label.is_some() && seen.made >= 2 {
        // Settle the loops of A, then the disk of A moves to B.
        clock.advance(Duration::ZERO);
        let app_b = hosts::app(&clock, 0xb2, None);
        hosts::copy_journal(&a.app, &app_b, &store, &a_local, &b_local);
        drop(app_b);
        let journal = journal::parse(&std::fs::read_to_string(&journal_path).unwrap()).unwrap();
        let label = seen.label.clone().unwrap_or_default();
        let (kind, visit) = stop.map_or(("after-commit", 0), |(c, n)| (if c == Class::CommitSwap { "commit-swap" } else { "pack-write" }, n));
        let check = oracle::Stop { seed, kind, visit, label: &label };
        seen.b = Some(mount_and_check(&clock, &store, &b_local, &journal, &check));
        seen.third = Some(mount_and_check(&clock, &store, &b_local, &journal, &check));
    }
    a.fs.test_set_pause_hook(None);
    seen.a_ended = a.teardown_with(&clock, Some(commit));
    if let Some(hs) = helpers {
        seen.helpers_ended &= hs.join();
    }
    seen.parked = fault.parked();
    seen.sleepers = clock.sleepers();
    seen.next_deadline = clock.next_deadline();
    seen
}

/// The stop of the tracer round: the first pack write of the finish of the
/// second try.
const TRACER_STOP: (Class, u64) = (Class::PackWrite, 1);

/// SC4 / D-19 (the tracer of plan 71-10): the finish of the first try of a
/// commit meets a busy store after its cut (held pack writes, one upload end
/// in the try), and the retry runs a second whole commit. Host A stops at a
/// pack write of the finish of the second try. Host B finds each
/// acknowledged byte and a whole head, and a third mount starts with no
/// error. The one-try commit path (`commit_now`, the path of `root commit`
/// before plan 71-08) makes no second try.
#[test]
fn commit_retry_after_a_made_cut_loses_no_acknowledged_data() {
    let _dog = crate::watchdog("commit_retry_after_a_made_cut_loses_no_acknowledged_data", crate::WATCHDOG);
    let seen = round(SEED, Some(TRACER_STOP));
    seen.print("sc4");
    seen.assert_sc4();
}

/// The seed of the load of `commit_retry_seeds_stop_at_each_visit_of_the_second_try`.
pub const SEEDS_LOAD: u64 = 0x7110_0000_0000_0002;
/// The most stop rounds of one class: a larger count of visits gets a
/// sample of this many, drawn from the seed.
const MOST_ROUNDS: u64 = 8;

/// The counts `n` of the stop rounds of a class with `total` visits: each
/// visit, or a sample of `MOST_ROUNDS` visits drawn from `seed` (the first
/// and the last visit are always in it).
fn stop_counts(seed: u64, total: u64) -> Vec<u64> {
    if total <= MOST_ROUNDS {
        return (1..=total).collect();
    }
    let mut picked = std::collections::BTreeSet::from([1, total]);
    let mut i = 0u64;
    while (picked.len() as u64) < MOST_ROUNDS {
        picked.insert(1 + content::splitmix(seed ^ i) % total);
        i += 1;
    }
    picked.into_iter().collect()
}

/// SC4 / D-19 (Task 2 of plan 71-10): one round with no stop counts the
/// visits of the finish of the second try (pack writes and the branch swap
/// of the commit thread); the commit is made, and host B finds the commit
/// and the writes after it. Then one round for each of these visits (or a
/// seeded sample of `MOST_ROUNDS`), each with its stop at that visit, and
/// the asserts of SC4. A failed round names its seed, its class and its
/// count; the test fails at the end with all of them.
#[test]
fn commit_retry_seeds_stop_at_each_visit_of_the_second_try() {
    let _dog = crate::watchdog("commit_retry_seeds_stop_at_each_visit_of_the_second_try", crate::WATCHDOG);
    let count = round(SEEDS_LOAD, None);
    count.print("sc4-count");
    count.assert_sc4();
    let visits = [Class::PackWrite, Class::CommitSwap].map(|c| (c, count.second_finish_visits(c)));
    eprintln!("sc4-count seed {SEEDS_LOAD:016x}: visits of the finish of the second try {visits:?}");
    assert!(visits.iter().all(|(_, n)| *n >= 1), "seed {SEEDS_LOAD:016x}: the finish of the second try has a visit of each class: {visits:?}");
    let mut fails = Vec::new();
    let mut rounds = 0;
    for (class, total) in visits {
        for n in stop_counts(SEEDS_LOAD, total) {
            rounds += 1;
            let r = crate::caught(|| {
                let seen = round(SEEDS_LOAD, Some((class, n)));
                seen.print(&format!("sc4 {class:?} {n}"));
                seen.assert_sc4();
            });
            if let Err(e) = r {
                fails.push(format!("seed {SEEDS_LOAD:016x} stop {class:?} n={n}: {e}"));
            }
        }
    }
    eprintln!("sc4: {rounds} stop rounds, {} failed", fails.len());
    assert!(fails.is_empty(), "{} of {rounds} SC4 rounds failed:\n{}", fails.len(), fails.join("\n"));
}
