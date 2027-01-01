//! In-process stress harness (Phase 18). N threads run mixed operations
//! against the `SliceFsFilesystem` core through the request handlers (no FUSE
//! mount). The data are checked against a model, and the report shows latency
//! histograms and the commit gate times.
//!
//! Three modes: `OneFile` (all threads on one shared file, each thread owns a
//! set of stripes), `ManyFiles` (each thread owns its names in its own
//! directory and in `shared`, and creates, renames, unlinks, writes, fsyncs
//! them) and `MultiHandle` (one shared file; each thread has a read-only, a
//! read-write and an `O_APPEND` handle on it). A commit thread runs
//! `timed_commit` beside the workers, at each `Config::commit_every` of the
//! clock of the run. The runs of the default suite are on a `ManualClock`:
//! each op that a worker starts moves it by `OP_TIME` (`Ctx::keep_going`), so
//! the commits fall at exact virtual times, and each commit pass stops all
//! workers until it ends. `long_run` and the spikes are on the system clock
//! (`Config::real_time`).
//!
//! With `serialize` on, a harness mutex lets one operation run at a time (N
//! threads). Lock order: the harness mutex first, then the commit gate (never
//! the harness mutex while the gate is held). The commit thread does not take
//! the harness mutex (as in the daemon). `serialize_off_target` runs every
//! mode with `serialize` off (Phase 19).
//!
//! File bytes are never held in RAM as a model: a block is a function of
//! (seed, file, block, version), and the model keeps only versions.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hdrhistogram::Histogram;
use metadata::wal::WalConfig;
use slicefs::stop::StopSignal;
use slicefs_cli::commit_timer::{timed_commit, CommitTimes};
use slicefs_cli::filesystem::{SliceFsFilesystem, DIRTY_BUDGET};
#[cfg(feature = "extended-tests")]
use slicefs_cli::filesystem::Admit;
#[cfg(feature = "extended-tests")]
use slicefs_cli::flusher;
use slicefs_cli::handlers::{
    self as h, retry_busy_with, AttrResult, CreateResult, DataResult, EmptyResult, EntryResult, OpenResult,
    ReaddirResult, Retried, RetryOpts, WriteResult,
};
use slicefs_traits::metadata::MetaError;
use storage_engine::{Clock, ManualClock};
use tempfile::TempDir;

const S_IFREG: u32 = 0o100_000;
const S_IFDIR: u32 = 0o040_000;
const BLOCK: usize = 4096;
/// Blocks in a stripe: the unit of ownership. Only the owner thread writes it.
const STRIPE: usize = 16;
const ROOT: u64 = 1;
const FILE_ID: u64 = 1;
/// Many-files mode: a file has at most 16 blocks (64 KiB), a thread at most
/// 32 live files.
const MAX_BLOCKS: usize = 16;
const MAX_LIVE: usize = 32;
/// The `Config::commit_every` of the counted runs, of one-file mode of
/// `serialize_off_target` and of the runs on the system clock, on the clock
/// of the run (virtual time in a run on the manual clock). The other timed
/// runs on the manual clock set their own (see `check_timed`).
const COMMIT_EVERY: Duration = Duration::from_millis(250);
/// The virtual time of one op of a run on the manual clock (measured in plan
/// 56-08). At 4 ms, `short_many_files` (160 ops, 640 ms) makes 2 commits in
/// the run, and 1 s of a timed run is 250 ops. The longest manual run is
/// `short_one_file` (600 ops, 2.4 s), 7.6 s below `retry::SLOT_YIELD` (10 s,
/// the hand-back of the park of a mount: the shortest end of a slot wait in
/// a mount). A larger value adds commits to the counted runs, and each commit
/// stops all workers, so the binary gets slower; below 3.125 ms,
/// `short_many_files` makes fewer than 2 commits in the run.
const OP_TIME: Duration = Duration::from_millis(4);
/// The step of the clock driver of the final stage of a run on the manual
/// clock (SC6): the first pause of a busy retry (`retry::PAUSE_MIN`).
const FINAL_STEP: Duration = slicefs_cli::retry::PAUSE_MIN;
/// Multi-handle mode: the size of one append record, and the most records
/// one thread appends (so the file and the dirty total stay small).
const RECORD: usize = 512;
const MAX_APPENDS: u64 = 256;

// ---- content: no file bytes in RAM -------------------------------------

fn splitmix(x: u64) -> u64 {
    let mut x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// The 4096 bytes of one block at one version. Version 0 is a never-written
/// block (zeros); every other version gives different bytes.
fn block_bytes(seed: u64, file_id: u64, block: u64, version: u32) -> Vec<u8> {
    if version == 0 {
        return vec![0; BLOCK];
    }
    let mut k = splitmix(seed);
    k = splitmix(k ^ file_id);
    k = splitmix(k ^ block);
    k = splitmix(k ^ u64::from(version));
    let mut out = Vec::with_capacity(BLOCK);
    for i in 0..(BLOCK / 8) as u64 {
        out.extend_from_slice(&splitmix(k.wrapping_add(i.wrapping_mul(0x9E37_79B9))).to_le_bytes());
    }
    out
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let o = splitmix(self.0);
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        o
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

// ---- configuration and model --------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    OneFile,
    ManyFiles,
    MultiHandle,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::OneFile => "one-file",
            Mode::ManyFiles => "many-files",
            Mode::MultiHandle => "multi-handle",
        }
    }
}

#[derive(Clone)]
struct Config {
    mode: Mode,
    threads: usize,
    /// Ops per thread in a counted run (use `usize::MAX` with `secs`).
    ops_per_thread: usize,
    /// A timed run: every worker stops at this deadline, in seconds of the
    /// clock of the run (virtual seconds when `real_time` is false).
    secs: Option<u64>,
    file_bytes: u64,
    seed: u64,
    serialize: bool,
    wal: WalConfig,
    /// The watchdog of `run` aborts the process if no step of the run ends
    /// in this time (see `stall_watchdog`).
    watchdog: Duration,
    /// The commit thread commits at each `commit_every` of the clock of the
    /// run. On the manual clock each pass stops all workers until it ends
    /// (about 1 s on a busy macOS host), so a timed run makes only the
    /// passes that its test names (`check_timed`).
    commit_every: Duration,
    /// The run ends in a crash: the commit thread makes no commit in the
    /// last `commit_every` of the clock of the run before the deadline and
    /// none at the end, so the log holds the end of the run.
    crash: bool,
    /// Drop every k-th unlocked step (`test_drop_every`; 0: off).
    drop_every: usize,
    /// The rule for dropped steps of the file system (`write.step_fallback`,
    /// #655). `None`: the default of the file system (`After(3)`).
    step_fallback: Option<slicefs::StepFallback>,
    /// Dirty limit of each open file in KiB (`test_set_dirty_limit`; 0: unchanged).
    dirty_limit_kib: usize,
    /// One-file mode: worker 0 runs only fsyncs of the file, one after the
    /// other, while the other workers write and read (an fsync loop).
    fsync_loop: bool,
    /// True: the run is on the system clock (`long_run` and the spikes).
    /// False: on a `ManualClock` that the ops move (the default suite).
    real_time: bool,
}

/// A number from the environment, with a range. Out of range panics with the
/// variable name; the value is only ever used as a number (never a path or a
/// command).
#[cfg(feature = "extended-tests")]
fn env_num(name: &str, default: u64, lo: u64, hi: u64) -> u64 {
    let Ok(s) = std::env::var(name) else { return default };
    let v: u64 = s.trim().parse().unwrap_or_else(|_| panic!("{name} must be a number in {lo}..={hi}"));
    assert!((lo..=hi).contains(&v), "{name} must be in {lo}..={hi}, got {v}");
    v
}

#[cfg(feature = "extended-tests")]
impl Config {
    /// The long run (by hand): `STRESS_THREADS` (1..=64, default 8),
    /// `STRESS_SECS` (1..=3600, default 60), `STRESS_FILE_MIB` (1..=4096,
    /// default 64), `STRESS_SEED`, `STRESS_SERIALIZE` (0 or 1, default 1),
    /// `STRESS_DROP_EVERY` (0..=1000, default 0: drop every k-th unlocked
    /// step), `STRESS_STEP_FALLBACK` (`off` or a number of 1 or more, default:
    /// the default of the file system; a test-only variable that sets the
    /// rule for dropped steps, see `step_fallback_from_env`) and
    /// `STRESS_DIRTY_LIMIT_KIB` (0..=1048576, default 0: the limit is
    /// unchanged). `STRESS_MODE` is read by `modes_from_env`.
    fn from_env(defaults: Config) -> Config {
        let secs = env_num("STRESS_SECS", 60, 1, 3600);
        let file_bytes = env_num("STRESS_FILE_MIB", 64, 1, 4096) << 20;
        // `run` also verifies every block of the file, one 4 KiB read at a time;
        // allow about 5000 verify reads per second on top of the timed run.
        let verify_secs = file_bytes / BLOCK as u64 / 5_000;
        Config {
            threads: env_num("STRESS_THREADS", 8, 1, 64) as usize,
            ops_per_thread: usize::MAX,
            secs: Some(secs),
            file_bytes,
            serialize: env_num("STRESS_SERIALIZE", 1, 0, 1) == 1,
            watchdog: Duration::from_secs(secs + 60 + verify_secs),
            drop_every: env_num("STRESS_DROP_EVERY", 0, 0, 1000) as usize,
            step_fallback: step_fallback_from_env(),
            dirty_limit_kib: env_num("STRESS_DIRTY_LIMIT_KIB", 0, 0, 1 << 20) as usize,
            real_time: true,
            ..defaults
        }
    }
}

/// `STRESS_STEP_FALLBACK`: `off` (the old rule: EIO after 16 dropped steps in
/// a row) or a number K of 1 or more (the next step runs locked after K
/// dropped steps in a row). Unset: `None`, the default of the file system.
/// The value is only ever used as this rule, never as a path or a command.
#[cfg(feature = "extended-tests")]
fn step_fallback_from_env() -> Option<slicefs::StepFallback> {
    let s = std::env::var("STRESS_STEP_FALLBACK").ok()?;
    match s.trim() {
        "off" => Some(slicefs::StepFallback::Off),
        n => {
            let k: u32 = n.parse().unwrap_or_else(|_| panic!("STRESS_STEP_FALLBACK must be `off` or a number of 1 or more"));
            assert!(k >= 1, "STRESS_STEP_FALLBACK must be `off` or a number of 1 or more, got {k}");
            Some(slicefs::StepFallback::After(k))
        }
    }
}

/// `STRESS_MODE`: `one-file`, `many-files`, `multi-handle` or `both`
/// (default: one-file and many-files).
#[cfg(feature = "extended-tests")]
fn modes_from_env() -> Vec<Mode> {
    match std::env::var("STRESS_MODE").as_deref() {
        Err(_) | Ok("both") => vec![Mode::OneFile, Mode::ManyFiles],
        Ok("one-file") => vec![Mode::OneFile],
        Ok("many-files") => vec![Mode::ManyFiles],
        Ok("multi-handle") => vec![Mode::MultiHandle],
        Ok(_) => panic!("STRESS_MODE must be one-file, many-files, multi-handle or both"),
    }
}

/// No unbounded wait: if the run does not end in `limit`, print the seed and
/// abort the process. Dropping the sender (the end of a run) stops the thread,
/// so it never fires in a later test of the same binary.
#[cfg(feature = "extended-tests")]
fn watchdog(limit: Duration, seed: u64) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("STRESS watchdog: no finish after {} s, seed={seed}", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// What a run does now, for the line of `stall_watchdog`.
#[derive(Clone, Copy, Debug)]
enum Stage {
    /// The store setup and the files or directories of the mode.
    Setup,
    /// The workers run, with the commit passes between their ops.
    Workers,
    /// The workers have ended: the last commit runs.
    FinalCommit,
    /// The check of the data against the model.
    Verify,
}

const STAGES: [Stage; 4] = [Stage::Setup, Stage::Workers, Stage::FinalCommit, Stage::Verify];

/// The progress of a run, for `stall_watchdog`: the real time at which the
/// last step ended (a setup step, a handler call, the end of the commit
/// thread), and what the run does now, for the line of the watchdog.
struct Progress {
    start: Instant,
    last_ms: AtomicU64,
    /// The `Stage` of the run (its index in `STAGES`).
    stage: AtomicUsize,
    /// The real time (ms from `start`) at which the commit pass that runs
    /// now began, plus one; 0 when no pass runs.
    pass_since: AtomicU64,
    /// The commit passes that ended.
    passes: AtomicU64,
    /// The manual clock of the run, and the busy counters of its store once
    /// the file system exists.
    clock: std::sync::OnceLock<Arc<ManualClock>>,
    busy: std::sync::OnceLock<Arc<storage_engine::BusyCounters>>,
}

impl Progress {
    fn new() -> Arc<Self> {
        Arc::new(Progress {
            start: Instant::now(),
            last_ms: AtomicU64::new(0),
            stage: AtomicUsize::new(0),
            pass_since: AtomicU64::new(0),
            passes: AtomicU64::new(0),
            clock: std::sync::OnceLock::new(),
            busy: std::sync::OnceLock::new(),
        })
    }

    /// The real time from `start`, in ms.
    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// A step ended.
    fn tick(&self) {
        self.last_ms.store(self.ms(), Ordering::SeqCst);
    }

    /// The real time since the last step ended.
    fn idle(&self) -> Duration {
        self.start.elapsed().saturating_sub(Duration::from_millis(self.last_ms.load(Ordering::SeqCst)))
    }

    fn set_stage(&self, stage: Stage) {
        self.stage.store(stage as usize, Ordering::SeqCst);
    }

    /// A commit pass begins (on the commit thread).
    fn pass_begins(&self) {
        self.pass_since.store(self.ms() + 1, Ordering::SeqCst);
    }

    /// The commit pass ends.
    fn pass_ends(&self) {
        self.pass_since.store(0, Ordering::SeqCst);
        self.passes.fetch_add(1, Ordering::SeqCst);
    }

    /// What the run does now, in one line: the stage, the commit pass that
    /// runs and for how long, the busy counters of the store and what the
    /// manual clock waits for (`ManualClock::describe`).
    fn describe(&self) -> String {
        let stage = STAGES[self.stage.load(Ordering::SeqCst).min(STAGES.len() - 1)];
        let since = self.pass_since.load(Ordering::SeqCst);
        let pass = match since {
            0 => "no commit pass runs".to_string(),
            s => format!("a commit pass runs for {} ms", self.ms().saturating_sub(s - 1)),
        };
        let busy = self.busy.get().map_or_else(|| "none yet".to_string(), |b| format!("{:?}", b.snapshot()));
        let clock = self.clock.get().map_or_else(|| "the system clock".to_string(), |m| m.describe());
        format!("stage {stage:?}; {pass}; {} passes ended; busy counters {busy}; {clock}", self.passes.load(Ordering::SeqCst))
    }
}

/// The hang guard of `run` (#582): if no step of the run ends in `limit`,
/// print the seed and what the run does (`Progress::describe`) and abort
/// the process. The run does real disk I/O (the setup of the store,
/// fsyncs, commits), so its whole time grows with the load of the host; a
/// slow run that makes progress is not a hang. A commit is not a step: the
/// commit thread commits for as long as the workers run, so its commits
/// would hide a worker that does not come back. Dropping the sender (the
/// end of the run) stops the thread.
///
/// The line goes to the standard error of the process with a write, not
/// with `eprintln!`: this thread inherits the output capture of the test
/// thread, `eprintln!` would write to the capture, and the abort loses it.
fn stall_watchdog(limit: Duration, seed: u64, progress: Arc<Progress>) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || loop {
        let idle = progress.idle();
        if idle >= limit {
            let line = format!("STRESS watchdog: no progress for {} s, seed={seed}: {}\n", limit.as_secs(), progress.describe());
            let _ = std::io::Write::write_all(&mut std::io::stderr().lock(), line.as_bytes());
            std::process::abort();
        }
        if let Err(mpsc::RecvTimeoutError::Disconnected) | Ok(()) = rx.recv_timeout(limit - idle) {
            return;
        }
    });
    tx
}

/// Stress builds (`--features deadlock-detect`): one process-wide thread asks
/// parking_lot for a lock cycle every second. On a cycle it prints each thread
/// with its backtrace and aborts. It is a detached thread: it ends with the
/// process, and nothing waits for it.
#[cfg(feature = "deadlock-detect")]
fn start_deadlock_watchdog() {
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        std::thread::spawn(|| {
            let cycles = loop {
                // real time: event poll: a lock cycle that parking_lot::deadlock::check_deadlock finds (checked once each second)
                std::thread::sleep(Duration::from_secs(1));
                let cycles = parking_lot::deadlock::check_deadlock();
                if !cycles.is_empty() {
                    break cycles;
                }
            };
            eprintln!("STRESS deadlock detected: {} cycle(s)", cycles.len());
            for (i, threads) in cycles.iter().enumerate() {
                for t in threads {
                    eprintln!("cycle {i} thread {:?}\n{:?}", t.thread_id(), t.backtrace());
                }
            }
            std::process::abort();
        });
    });
}

#[cfg(not(feature = "deadlock-detect"))]
fn start_deadlock_watchdog() {}

fn seed_from_env() -> u64 {
    match std::env::var("STRESS_SEED") {
        Ok(s) => s.trim().parse().expect("STRESS_SEED must be a number"),
        Err(_) => SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos() as u64,
    }
}

/// One-file mode. Per 4 KiB block, two versions: `committed` (the last write
/// that returned Ok) and `pending` (the last write that was started).
struct FileModel {
    committed: Vec<AtomicU32>,
    pending: Vec<AtomicU32>,
}

impl FileModel {
    fn new(blocks: usize) -> Self {
        Self {
            committed: (0..blocks).map(|_| AtomicU32::new(0)).collect(),
            pending: (0..blocks).map(|_| AtomicU32::new(0)).collect(),
        }
    }
}

/// One-file and multi-handle modes. `appends[t]`: the records thread `t`
/// has appended (multi-handle mode; each append that returned Ok).
struct OneFile {
    model: FileModel,
    ino: u64,
    appends: Vec<AtomicU64>,
}

/// Multi-handle mode: record `k` of thread `t`, 512 bytes. The first 16
/// bytes name it; the rest is a function of (seed, t, k).
fn append_record(seed: u64, t: u64, k: u64) -> Vec<u8> {
    let mut r = Vec::with_capacity(RECORD);
    r.extend_from_slice(&t.to_le_bytes());
    r.extend_from_slice(&k.to_le_bytes());
    let key = splitmix(splitmix(seed ^ 0x5eed) ^ (t << 32) ^ k);
    for i in 0..((RECORD - 16) / 8) as u64 {
        r.extend_from_slice(&splitmix(key.wrapping_add(i)).to_le_bytes());
    }
    r
}

/// Many-files mode: the directories of the run.
struct Dirs {
    shared: u64,
    per_thread: Vec<u64>,
}

/// Many-files mode: one live file of one thread. Versions only.
struct Ent {
    ino: u64,
    ver: [u32; MAX_BLOCKS],
    /// File length in blocks (the highest written block + 1).
    len: usize,
    fh: Option<u64>,
}

/// Many-files mode: the model of one thread, keyed by (dir ino, name).
struct ThreadModel {
    files: BTreeMap<(u64, String), Ent>,
}

#[derive(Debug)]
struct Mismatch {
    op: &'static str,
    block: Option<u64>,
    detail: String,
}

fn errno_mismatch(op: &'static str, errno: i32) -> Mismatch {
    Mismatch { op, block: None, detail: format!("errno {errno}") }
}

fn mm(op: &'static str, detail: String) -> Mismatch {
    Mismatch { op, block: None, detail }
}

// ---- histograms ----------------------------------------------------------

fn hist() -> Histogram<u64> {
    Histogram::<u64>::new_with_bounds(1, 60_000_000_000, 3).unwrap()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Read,
    Write,
    Fsync,
    Create,
    Rename,
    Unlink,
    Open,
    Release,
    Lookup,
    Append,
}

const KIND_NAMES: [&str; 10] =
    ["read", "write", "fsync", "create", "rename", "unlink", "open", "release", "lookup", "append"];

struct Hists {
    ops: Vec<Histogram<u64>>,
    gate_wait: Histogram<u64>,
    gate_hold: Histogram<u64>,
}

impl Hists {
    fn new() -> Self {
        Self { ops: KIND_NAMES.iter().map(|_| hist()).collect(), gate_wait: hist(), gate_hold: hist() }
    }
    fn add(&mut self, o: &Hists) {
        for (a, b) in self.ops.iter_mut().zip(&o.ops) {
            a.add(b).unwrap();
        }
        self.gate_wait.add(&o.gate_wait).unwrap();
        self.gate_hold.add(&o.gate_hold).unwrap();
    }
}

/// The commit thread: times of `timed_commit`.
struct CommitHists {
    gate_wait: Histogram<u64>,
    hold: Histogram<u64>,
    total: Histogram<u64>,
}

impl CommitHists {
    fn new() -> Self {
        Self { gate_wait: hist(), hold: hist(), total: hist() }
    }
}

fn ns(d: Duration) -> u64 {
    d.as_nanos() as u64
}

// ---- file system setup -----------------------------------------------------

fn new_fs(store: &Path, config: WalConfig) -> SliceFsFilesystem {
    common::new_fs_with(store, config)
}

// ---- the run ---------------------------------------------------------------

/// The SC4 fsync loop has a shared virtual deadline. Its fast fsync lane
/// can otherwise consume the entire 1000-op clock budget before the writers
/// are even scheduled. Each synchronized wave reserves one op for each
/// writer and thirteen for the dedicated fsync lane (650/350 over 50 waves).
/// Both rendezvous are outside the commit gate and all handler locks.
struct FsyncWave(Barrier);

impl FsyncWave {
    fn new(threads: usize) -> Self {
        Self(Barrier::new(threads))
    }

    fn quota(thread: usize) -> usize {
        if thread == 0 { 13 } else { 1 }
    }

    fn begin(&self, may_start: impl FnOnce() -> bool) -> bool {
        self.0.wait();
        // Nobody can advance the clock until everybody has observed the
        // same halt/deadline state. At a wave boundary all prior ops ended.
        let start = may_start();
        self.0.wait();
        start
    }
}

/// Everything a run needs and leaves behind: the file system (kept alive so a
/// test can look at it after the run), the temp dir, and the models.
struct Ctx {
    fs: SliceFsFilesystem,
    _dir: TempDir,
    gate: Arc<chunk_store::sync::raw::RwLock<()>>,
    serial: Mutex<()>,
    cfg: Config,
    one: Option<OneFile>,
    dirs: Option<Dirs>,
    /// Handler calls running now, and the most seen at once (inside the gate).
    inflight: AtomicUsize,
    max_inflight: AtomicUsize,
    /// The clock of the run (`fs.clock()`).
    clock: Arc<dyn Clock>,
    /// The same clock in a run on the manual clock: each admitted op moves it.
    manual: Option<Arc<ManualClock>>,
    /// A timed run ends at this time of `clock`; `halt` ends it early (too
    /// many mismatches).
    deadline: Option<Duration>,
    halt: AtomicBool,
    ops_done: AtomicUsize,
    /// Each handler call that ends is a step for the watchdog of `run`.
    progress: Arc<Progress>,
    /// The disk syncs (`FileSync::Full`) that the worker and commit threads
    /// of the run made (`storage::syncs_on_this_thread`).
    syncs: AtomicU64,
    /// The fsyncs that ran while another handler call ran (inside the gate).
    fsync_overlaps: AtomicUsize,
    /// Explicit write/fsync request overlap, not two unrelated fsyncs.
    write_inflight: AtomicUsize,
    fsync_inflight: AtomicUsize,
    fsync_write_overlaps: AtomicUsize,
    /// Only the SC4 workload uses mixed-admission waves.
    fsync_wave: Option<FsyncWave>,
}

/// What `run` returns: the context, the many-files models, the mismatches and
/// the report. The tests assert on it (and a self-test plants a bug in it).
struct Outcome {
    ctx: Ctx,
    models: Vec<ThreadModel>,
    mismatches: Vec<Mismatch>,
    report: Report,
    /// The step counters (#655) when the setup was over and the workers had
    /// not begun: a case that asserts the steps of the workers takes the
    /// difference to the counters at the end.
    setup_steps: storage_engine::BusySnapshot,
}

/// What a worker returns.
struct WorkerOut {
    mismatches: Vec<Mismatch>,
    model: Option<ThreadModel>,
}

fn mkdir(fs: &SliceFsFilesystem, parent: u64, name: &str, seed: u64) -> u64 {
    match h::handle_mkdir(fs, parent, name, S_IFDIR | 0o755, 0o022, 501, 20) {
        EntryResult::Ok(ino, _) => ino,
        EntryResult::Error(e) => panic!("seed={seed} mkdir {name} errno {e}"),
    }
}

/// The op kinds of the many-files mix, with weights in percent.
#[derive(Clone, Copy, PartialEq)]
enum Op {
    Create,
    Write,
    Read,
    Fsync,
    Rename,
    Unlink,
    Release,
    Open,
}

const MIX: [(Op, usize); 8] = [
    (Op::Create, 15),
    (Op::Write, 25),
    (Op::Read, 20),
    (Op::Fsync, 5),
    (Op::Rename, 10),
    (Op::Unlink, 10),
    (Op::Release, 10),
    (Op::Open, 5),
];

fn pick_op(rng: &mut Rng) -> Op {
    let mut r = rng.below(100);
    for (op, w) in MIX {
        if r < w {
            return op;
        }
        r -= w;
    }
    Op::Create
}

impl Ctx {
    /// Checked by a worker before each op, with no lock held: false when the
    /// run is over. On the manual clock each op that it admits moves the
    /// clock by `OP_TIME`; the move stops at each commit deadline and waits
    /// until the commit pass has ended.
    fn keep_going(&self, found: usize) -> bool {
        if found >= 50 {
            self.halt.store(true, Ordering::SeqCst);
        }
        if self.halt.load(Ordering::SeqCst) || self.deadline.is_some_and(|d| self.clock.now() >= d) {
            return false;
        }
        self.admit_op();
        true
    }

    fn admit_op(&self) {
        self.ops_done.fetch_add(1, Ordering::Relaxed);
        if let Some(manual) = &self.manual {
            assert_eq!(
                manual.sleepers(),
                0,
                "seed={}: a thread sleeps on the manual clock in a stress run: a wait that the clock-wait table of plan 56-05 calls unreachable was reached",
                self.cfg.seed
            );
            manual.advance(OP_TIME);
        }
    }

    /// The fair SC4 wave begins only after every worker reaches the boundary.
    /// A failed open or the mismatch limit marks halt before rendezvous, so
    /// every worker exits together without waiting while holding a gate.
    fn begin_fsync_wave(&self, found: usize) -> bool {
        if found >= 50 {
            self.halt.store(true, Ordering::SeqCst);
        }
        self.fsync_wave.as_ref().expect("SC4 wave").begin(|| {
            !self.halt.load(Ordering::SeqCst) && self.deadline.is_some_and(|d| self.clock.now() < d)
        })
    }

    /// One operation: the harness mutex (serialize mode), then the commit gate
    /// through `gate_shared` (as `fuse_callbacks.rs` does), then the handler. The latency is the
    /// handler call only; the gate wait and hold are timed apart.
    fn gated<R>(&self, hs: &mut Hists, kind: Kind, f: impl FnOnce() -> R) -> R {
        let _s = self.cfg.serialize.then(|| self.serial.lock().unwrap());
        let w = Instant::now();
        let g = self.fs.gate_shared();
        let acquired = Instant::now();
        hs.gate_wait.saturating_record(ns(acquired - w));
        let n = self.inflight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_inflight.fetch_max(n, Ordering::SeqCst);
        if kind == Kind::Fsync && n > 1 {
            self.fsync_overlaps.fetch_add(1, Ordering::SeqCst);
        }
        if self.fsync_wave.is_some() {
            // This is observation only: no synchronization or wait under the
            // shared commit gate. Count real overlapping request lifetimes.
            match kind {
                Kind::Write => {
                    self.write_inflight.fetch_add(1, Ordering::SeqCst);
                    if self.fsync_inflight.load(Ordering::SeqCst) > 0 {
                        self.fsync_write_overlaps.fetch_add(1, Ordering::SeqCst);
                    }
                }
                Kind::Fsync => {
                    self.fsync_inflight.fetch_add(1, Ordering::SeqCst);
                    if self.write_inflight.load(Ordering::SeqCst) > 0 {
                        self.fsync_write_overlaps.fetch_add(1, Ordering::SeqCst);
                    }
                }
                _ => {}
            }
        }
        let r = f();
        if self.fsync_wave.is_some() {
            match kind {
                Kind::Write => { self.write_inflight.fetch_sub(1, Ordering::SeqCst); }
                Kind::Fsync => { self.fsync_inflight.fetch_sub(1, Ordering::SeqCst); }
                _ => {}
            }
        }
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        let op_ns = ns(acquired.elapsed());
        drop(g);
        self.progress.tick();
        let hold = ns(acquired.elapsed());
        hs.ops[kind as usize].saturating_record(op_ns);
        hs.gate_hold.saturating_record(hold);
        r
    }

    // ---- one-file mode ----

    fn read_blocks(&self, hs: &mut Hists, fh_ino: u64, first: usize, n: usize, out: &mut Vec<Mismatch>) {
        let one = self.one.as_ref().expect("one-file context");
        let c0: Vec<u32> = (first..first + n).map(|b| one.model.committed[b].load(Ordering::SeqCst)).collect();
        let r = self.gated(hs, Kind::Read, || {
            h::handle_read(&self.fs, fh_ino, (first * BLOCK) as u64, (n * BLOCK) as u32)
        });
        let p1: Vec<u32> = (first..first + n).map(|b| one.model.pending[b].load(Ordering::SeqCst)).collect();
        let data = match r {
            DataResult::Ok(d) => d,
            DataResult::Error(e) => return out.push(errno_mismatch("read", e)),
        };
        if data.len() != n * BLOCK {
            return out.push(Mismatch {
                op: "read",
                block: Some(first as u64),
                detail: format!("short read: {} of {}", data.len(), n * BLOCK),
            });
        }
        for i in 0..n {
            let got = &data[i * BLOCK..(i + 1) * BLOCK];
            let block = (first + i) as u64;
            let ok = (c0[i]..=p1[i].max(c0[i]))
                .any(|v| block_bytes(self.cfg.seed, FILE_ID, block, v) == got);
            if !ok {
                out.push(Mismatch {
                    op: "read",
                    block: Some(block),
                    detail: format!("bytes match no version in {}..={}", c0[i], p1[i]),
                });
            }
        }
    }

    fn write_blocks(&self, hs: &mut Hists, fh: u64, first: usize, n: usize, out: &mut Vec<Mismatch>) {
        let one = self.one.as_ref().expect("one-file context");
        let mut buf = Vec::with_capacity(n * BLOCK);
        #[allow(clippy::needless_range_loop, reason = "the index is also the block number; it must stay in range")]
        for b in first..first + n {
            // Only the owner writes this block: pending is the last version.
            let v = one.model.pending[b].load(Ordering::SeqCst) + 1;
            one.model.pending[b].store(v, Ordering::SeqCst);
            buf.extend_from_slice(&block_bytes(self.cfg.seed, FILE_ID, b as u64, v));
        }
        let r = self.gated(hs, Kind::Write, || h::handle_write(&self.fs, fh, (first * BLOCK) as u64, &buf));
        match r {
            WriteResult::Ok(k) if k as usize == buf.len() => {
                for b in first..first + n {
                    let v = one.model.pending[b].load(Ordering::SeqCst);
                    one.model.committed[b].store(v, Ordering::SeqCst);
                }
            }
            WriteResult::Ok(k) => out.push(Mismatch {
                op: "write",
                block: Some(first as u64),
                detail: format!("short write: {k} of {}", buf.len()),
            }),
            WriteResult::Error(e) => out.push(errno_mismatch("write", e)),
        }
    }

    fn worker_one_file(&self, t: usize, hs: &mut Hists) -> WorkerOut {
        let one = self.one.as_ref().expect("one-file context");
        let mut out = Vec::new();
        let blocks = one.model.committed.len();
        let stripes = blocks / STRIPE;
        let owned: Vec<usize> = (0..stripes).filter(|s| s % self.cfg.threads == t).collect();
        let mut rng = Rng(self.cfg.seed ^ ((t as u64 + 1) << 40));
        let fh = match self.open_fh(hs, one.ino) {
            Ok(fh) => fh,
            Err(m) => {
                if self.fsync_wave.is_some() {
                    self.halt.store(true, Ordering::SeqCst);
                    assert!(!self.begin_fsync_wave(0), "failed open must stop all wave workers");
                }
                return WorkerOut { mismatches: vec![m], model: None };
            }
        };
        for op in 0..self.cfg.ops_per_thread {
            if self.fsync_wave.is_some() {
                if op.is_multiple_of(FsyncWave::quota(t)) && !self.begin_fsync_wave(out.len()) {
                    break;
                }
                // The whole wave fits the remaining budget, and each lane
                // may consume only its quota before the next rendezvous.
                self.admit_op();
            } else if !self.keep_going(out.len()) {
                break;
            }
            if self.cfg.fsync_loop && t == 0 {
                // The fsync loop: only fsyncs of the file, at the same time as
                // the writes of the other workers.
                self.fsync_fh(hs, one.ino, fh, &mut out);
            } else if rng.below(25) == 0 {
                self.fsync_fh(hs, one.ino, fh, &mut out);
            } else if !owned.is_empty() && rng.below(100) < 60 {
                let first = owned[rng.below(owned.len())] * STRIPE;
                let n = 1 + rng.below(STRIPE);
                let start = first + rng.below(STRIPE - n + 1);
                self.write_blocks(hs, fh, start, n, &mut out);
                // A check after each step: read the written range back.
                self.read_blocks(hs, one.ino, start, n, &mut out);
            } else {
                let n = 1 + rng.below(STRIPE);
                let start = rng.below(blocks - n + 1);
                self.read_blocks(hs, one.ino, start, n, &mut out);
            }
        }
        self.release_fh(hs, one.ino, fh, &mut out);
        WorkerOut { mismatches: out, model: None }
    }

    // ---- multi-handle mode ----

    /// One shared file, three handles per thread: read-only, read-write and
    /// read-write with `O_APPEND` (POSIX.1 2.9.7, ROADMAP Phase 19 criterion
    /// 6). Writes go through the read-write handle, one owned block at a
    /// time; the read after each write (visibility) and the other reads use
    /// the inode of the read-only handle (`handle_read` takes the inode). Each
    /// block read must be exactly one allowed version (all or none). Appends
    /// go through the append handle with a wrong offset on purpose; they land
    /// after the block region (checked by `verify_appends`).
    fn worker_multi_handle(&self, t: usize, hs: &mut Hists) -> WorkerOut {
        let one = self.one.as_ref().expect("multi-handle context");
        let mut out = Vec::new();
        let blocks = one.model.committed.len();
        let owned: Vec<usize> = (0..blocks / STRIPE).filter(|s| s % self.cfg.threads == t).collect();
        let mut rng = Rng(self.cfg.seed ^ ((t as u64 + 1) << 40) ^ 0xa11);
        let mut fhs = Vec::new();
        for flags in [libc::O_RDONLY, libc::O_RDWR, libc::O_RDWR | libc::O_APPEND] {
            match self.open_flags(hs, one.ino, flags) {
                Ok(fh) => fhs.push(fh),
                Err(m) => {
                    out.push(m);
                    break;
                }
            }
        }
        if let [_ro, rw, ap] = fhs[..] {
            let mut k = 0u64;
            for _ in 0..self.cfg.ops_per_thread {
                if !self.keep_going(out.len()) {
                    break;
                }
                let r = rng.below(100);
                if r < 4 {
                    self.fsync_fh(hs, one.ino, rw, &mut out);
                } else if r < 44 && !owned.is_empty() {
                    let b = owned[rng.below(owned.len())] * STRIPE + rng.below(STRIPE);
                    self.write_blocks(hs, rw, b, 1, &mut out);
                    // A completed write is visible through the read-only handle.
                    self.read_blocks(hs, one.ino, b, 1, &mut out);
                } else if r < 64 && k < MAX_APPENDS {
                    let rec = append_record(self.cfg.seed, t as u64, k);
                    let wrong = if k.is_multiple_of(2) { 0 } else { 999_999 + k };
                    match self.gated(hs, Kind::Append, || h::handle_write(&self.fs, ap, wrong, &rec)) {
                        WriteResult::Ok(n) if n as usize == RECORD => {
                            k += 1;
                            one.appends[t].store(k, Ordering::SeqCst);
                        }
                        WriteResult::Ok(n) => out.push(mm("append", format!("short append: {n} of {RECORD}"))),
                        WriteResult::Error(e) => out.push(errno_mismatch("append", e)),
                    }
                } else {
                    let n = 1 + rng.below(STRIPE);
                    let start = rng.below(blocks - n + 1);
                    self.read_blocks(hs, one.ino, start, n, &mut out);
                }
            }
        }
        for fh in fhs {
            self.release_fh(hs, one.ino, fh, &mut out);
        }
        WorkerOut { mismatches: out, model: None }
    }

    // ---- handler wrappers used by all modes ----

    fn open_fh(&self, hs: &mut Hists, ino: u64) -> Result<u64, Mismatch> {
        self.open_flags(hs, ino, libc::O_RDWR)
    }

    fn open_flags(&self, hs: &mut Hists, ino: u64, flags: i32) -> Result<u64, Mismatch> {
        match self.gated(hs, Kind::Open, || h::handle_open(&self.fs, ino, flags)) {
            OpenResult::Ok(fh, _) => Ok(fh),
            OpenResult::Error(e) => Err(errno_mismatch("open", e)),
        }
    }

    fn fsync_fh(&self, hs: &mut Hists, ino: u64, fh: u64, out: &mut Vec<Mismatch>) {
        if let EmptyResult::Error(e) = self.gated(hs, Kind::Fsync, || h::handle_fsync(&self.fs, ino, fh)) {
            out.push(errno_mismatch("fsync", e));
        }
    }

    fn release_fh(&self, hs: &mut Hists, ino: u64, fh: u64, out: &mut Vec<Mismatch>) {
        if let EmptyResult::Error(e) = self.gated(hs, Kind::Release, || h::handle_release(&self.fs, ino, fh)) {
            out.push(errno_mismatch("release", e));
        }
    }

    /// `Some(ino)` if the name exists, `None` on ENOENT; any other error is a mismatch.
    fn lookup(&self, hs: &mut Hists, dir: u64, name: &str, out: &mut Vec<Mismatch>) -> Option<(u64, u64)> {
        match self.gated(hs, Kind::Lookup, || h::handle_lookup(&self.fs, dir, name)) {
            EntryResult::Ok(ino, attr) => Some((ino, attr.size)),
            EntryResult::Error(e) if e == libc::ENOENT => None,
            EntryResult::Error(e) => {
                out.push(errno_mismatch("lookup", e));
                None
            }
        }
    }

    // ---- many-files mode ----

    /// Read `n` blocks from `first` of a live file and compare with the model.
    fn read_ent(&self, hs: &mut Hists, ent: &Ent, name: &str, first: usize, n: usize, out: &mut Vec<Mismatch>) {
        let r = self.gated(hs, Kind::Read, || {
            h::handle_read(&self.fs, ent.ino, (first * BLOCK) as u64, (n * BLOCK) as u32)
        });
        let data = match r {
            DataResult::Ok(d) => d,
            DataResult::Error(e) => return out.push(mm("read", format!("{name}: errno {e}"))),
        };
        if data.len() != n * BLOCK {
            return out.push(mm("read", format!("{name}: short read {} of {}", data.len(), n * BLOCK)));
        }
        for i in 0..n {
            let b = first + i;
            if data[i * BLOCK..(i + 1) * BLOCK] != block_bytes(self.cfg.seed, ent.ino, b as u64, ent.ver[b])[..] {
                out.push(Mismatch {
                    op: "read",
                    block: Some(b as u64),
                    detail: format!("{name}: block differs from version {}", ent.ver[b]),
                });
            }
        }
    }

    /// Write 1..=4 blocks at a random place, then read them back.
    fn write_ent(&self, hs: &mut Hists, ent: &mut Ent, name: &str, rng: &mut Rng, out: &mut Vec<Mismatch>) {
        let fh = match ent.fh {
            Some(fh) => fh,
            None => match self.open_fh(hs, ent.ino) {
                Ok(fh) => {
                    ent.fh = Some(fh);
                    fh
                }
                Err(m) => return out.push(m),
            },
        };
        let n = 1 + rng.below(4);
        let start = rng.below(MAX_BLOCKS - n + 1);
        let mut ver = ent.ver;
        let mut buf = Vec::with_capacity(n * BLOCK);
        #[allow(clippy::needless_range_loop, reason = "the index is also the block number; it must stay in range")]
        for b in start..start + n {
            ver[b] += 1;
            buf.extend_from_slice(&block_bytes(self.cfg.seed, ent.ino, b as u64, ver[b]));
        }
        match self.gated(hs, Kind::Write, || h::handle_write(&self.fs, fh, (start * BLOCK) as u64, &buf)) {
            WriteResult::Ok(k) if k as usize == buf.len() => {
                ent.ver = ver;
                ent.len = ent.len.max(start + n);
                self.read_ent(hs, ent, name, start, n, out);
            }
            WriteResult::Ok(k) => out.push(mm("write", format!("{name}: short write {k} of {}", buf.len()))),
            WriteResult::Error(e) => out.push(mm("write", format!("{name}: errno {e}"))),
        }
    }

    fn worker_many_files(&self, t: usize, hs: &mut Hists) -> WorkerOut {
        let dirs = self.dirs.as_ref().expect("many-files context");
        let own = dirs.per_thread[t];
        let mut out: Vec<Mismatch> = Vec::new();
        let mut files: BTreeMap<(u64, String), Ent> = BTreeMap::new();
        let mut rng = Rng(self.cfg.seed ^ ((t as u64 + 1) << 40));
        let mut counter = 0usize;
        let fresh = |counter: &mut usize| {
            *counter += 1;
            format!("t{t}-{counter}")
        };

        for _ in 0..self.cfg.ops_per_thread {
            if !self.keep_going(out.len()) {
                break;
            }
            let mut op = pick_op(&mut rng);
            // Targets: pick a key that fits the op; no target means create.
            let keys_where = |p: &dyn Fn(&Ent) -> bool, files: &BTreeMap<(u64, String), Ent>| -> Vec<(u64, String)> {
                files.iter().filter(|(_, e)| p(e)).map(|(k, _)| k.clone()).collect()
            };
            let mut cands = match op {
                Op::Create => Vec::new(),
                Op::Write | Op::Rename | Op::Unlink => keys_where(&|_| true, &files),
                Op::Read => keys_where(&|e| e.len > 0, &files),
                Op::Fsync | Op::Release => keys_where(&|e| e.fh.is_some(), &files),
                Op::Open => keys_where(&|e| e.fh.is_none(), &files),
            };
            if op == Op::Create && files.len() >= MAX_LIVE {
                op = Op::Unlink;
                cands = keys_where(&|_| true, &files);
            }
            if op != Op::Create && cands.is_empty() {
                op = Op::Create;
            }
            match op {
                Op::Create => {
                    let dir = if rng.below(2) == 0 { own } else { dirs.shared };
                    let name = fresh(&mut counter);
                    let r = self.gated(hs, Kind::Create, || {
                        h::handle_create(&self.fs, dir, &name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR)
                    });
                    let (ino, fh) = match r {
                        CreateResult::Ok(ino, fh, _) => (ino, fh),
                        CreateResult::Error(e) => {
                            out.push(mm("create", format!("{name}: errno {e}")));
                            continue;
                        }
                    };
                    let mut ent = Ent { ino, ver: [0; MAX_BLOCKS], len: 0, fh: Some(fh) };
                    match self.lookup(hs, dir, &name, &mut out) {
                        Some((i, 0)) if i == ino => {}
                        other => out.push(mm("create", format!("{name}: lookup after create gave {other:?}, want ino {ino} size 0"))),
                    }
                    self.write_ent(hs, &mut ent, &name, &mut rng, &mut out);
                    if rng.below(2) == 0 {
                        self.release_fh(hs, ino, fh, &mut out);
                        ent.fh = None;
                    }
                    files.insert((dir, name), ent);
                }
                Op::Write => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ent = files.get_mut(&key).unwrap();
                    self.write_ent(hs, ent, &key.1, &mut rng, &mut out);
                }
                Op::Read => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ent = &files[&key];
                    let n = 1 + rng.below(ent.len);
                    let first = rng.below(ent.len - n + 1);
                    self.read_ent(hs, ent, &key.1, first, n, &mut out);
                }
                Op::Fsync => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ent = &files[&key];
                    self.fsync_fh(hs, ent.ino, ent.fh.unwrap(), &mut out);
                }
                Op::Release => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ent = files.get_mut(&key).unwrap();
                    self.release_fh(hs, ent.ino, ent.fh.take().unwrap(), &mut out);
                }
                Op::Open => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ent = files.get_mut(&key).unwrap();
                    match self.open_fh(hs, ent.ino) {
                        Ok(fh) => ent.fh = Some(fh),
                        Err(m) => out.push(m),
                    }
                }
                Op::Rename => {
                    let key = cands[rng.below(cands.len())].clone();
                    let ndir = if rng.below(2) == 0 { own } else { dirs.shared };
                    let nname = fresh(&mut counter);
                    let r = self.gated(hs, Kind::Rename, || {
                        h::handle_rename(&self.fs, key.0, &key.1, ndir, &nname, 0)
                    });
                    match r {
                        EmptyResult::Ok => {
                            let ent = files.remove(&key).unwrap();
                            match self.lookup(hs, ndir, &nname, &mut out) {
                                Some((i, _)) if i == ent.ino => {}
                                other => out.push(mm("rename", format!("{nname}: lookup after rename gave {other:?}, want ino {}", ent.ino))),
                            }
                            if let Some((i, _)) = self.lookup(hs, key.0, &key.1, &mut out) {
                                out.push(mm("rename", format!("{}: old name still resolves to ino {i}", key.1)));
                            }
                            files.insert((ndir, nname), ent);
                        }
                        EmptyResult::Error(e) => out.push(mm("rename", format!("{} -> {nname}: errno {e}", key.1))),
                    }
                }
                Op::Unlink => {
                    let key = cands[rng.below(cands.len())].clone();
                    let mut ent = files.remove(&key).unwrap();
                    if let Some(fh) = ent.fh.take() {
                        self.release_fh(hs, ent.ino, fh, &mut out);
                    }
                    match self.gated(hs, Kind::Unlink, || h::handle_unlink(&self.fs, key.0, &key.1)) {
                        EmptyResult::Ok => {
                            if let Some((i, _)) = self.lookup(hs, key.0, &key.1, &mut out) {
                                out.push(mm("unlink", format!("{}: still resolves to ino {i}", key.1)));
                            }
                        }
                        EmptyResult::Error(e) => {
                            out.push(mm("unlink", format!("{}: errno {e}", key.1)));
                            files.insert(key, ent);
                        }
                    }
                }
            }
        }
        // Close what is still open, so the final check opens files fresh.
        for ((_, name), ent) in files.iter_mut() {
            if let Some(fh) = ent.fh.take() {
                let mut tmp = Vec::new();
                self.release_fh(hs, ent.ino, fh, &mut tmp);
                out.extend(tmp.into_iter().map(|m| mm(m.op, format!("{name}: {}", m.detail))));
            }
        }
        WorkerOut { mismatches: out, model: Some(ThreadModel { files }) }
    }

    /// The commit thread: `timed_commit` at each `Config::commit_every` of the
    /// clock of `stop`, and once more after the stop (the workers are done by
    /// then).
    fn commit_loop(&self, stop: &StopSignal) -> (CommitHists, Vec<Mismatch>) {
        self.commit_loop_every(stop, self.cfg.commit_every, false)
    }

    /// `commit_loop` with another interval (the S7 baseline uses the daemon's).
    /// It waits on `stop` (a stop wakes it at once). On a manual clock the
    /// caller takes the track of the loop (`StopSignal::track`) before the
    /// first op, so the clock stops at each commit deadline until the pass
    /// has ended.
    /// With `log_each` the loop prints one `S7 commit` line per commit.
    fn commit_loop_every(&self, stop: &StopSignal, every: Duration, log_each: bool) -> (CommitHists, Vec<Mismatch>) {
        let mut ch = CommitHists::new();
        let mut out = Vec::new();
        let mut n = 0u64;
        loop {
            let stopped = stop.wait(every);
            let tail = self.cfg.crash && (stopped || self.deadline.is_some_and(|d| self.clock.now() + every > d));
            if !tail {
                self.progress.pass_begins();
                let (r, why) = match commit_retry(&self.fs, || timed_commit(&self.fs, &self.gate)) {
                    Retried::Done(r) => (r, None),
                    Retried::GaveUp { last, why, .. } => (last, Some(why)),
                };
                self.progress.pass_ends();
                match r {
                    Ok(Some(t)) => {
                        ch.gate_wait.saturating_record(ns(t.gate_wait));
                        ch.hold.saturating_record(ns(t.hold));
                        ch.total.saturating_record(ns(t.total));
                        n += 1;
                        if log_each {
                            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                            println!(
                                "S7 commit n={n} t={}.{:03} gate_wait_ms={:.1} hold_ms={:.1} total_ms={:.1}",
                                now.as_secs(),
                                now.subsec_millis(),
                                ms(ns(t.gate_wait)),
                                ms(ns(t.hold)),
                                ms(ns(t.total))
                            );
                        }
                    }
                    Ok(None) => out.push(mm("commit", "no commit: the file system is shut down".to_string())),
                    Err(e) => out.push(mm(
                        "commit",
                        match why {
                            Some(why) => format!("the store stayed busy, the retry gave up ({why:?}): {e:?}"),
                            None => format!("{e:?}"),
                        },
                    )),
                }
            }
            if stopped {
                return (ch, out);
            }
        }
    }
}

/// The commit retry of the harness (`commit_loop_every`, the commits at each
/// interval and the last one): `attempt` makes one commit. A commit that
/// meets a busy store tries again while the store makes progress (the one
/// blocking busy-retry, WAIT-03). Busy is the type of the result
/// (`MetaError::Busy`), not the busy mark of the thread: since Plan 71-04 the
/// cut site of a commit takes the mark and gives `MetaError::busy_unknown()`
/// (SC6, R3-W4).
fn commit_retry(fs: &SliceFsFilesystem, attempt: impl FnMut() -> Result<Option<CommitTimes>, MetaError>) -> Retried<Result<Option<CommitTimes>, MetaError>> {
    let typed = RetryOpts { busy_by_result: true, ..RetryOpts::default() };
    retry_busy_with(fs, "commit", typed, attempt, |r| matches!(r, Err(MetaError::Busy { .. })))
}

/// One-file mode, after the join: every block of the file, read through the
/// handler, must equal the model's `committed` version.
fn verify_files(ctx: &Ctx) -> Vec<Mismatch> {
    let one = ctx.one.as_ref().expect("one-file context");
    let mut out = Vec::new();
    let mut hs = Hists::new();
    for b in 0..one.model.committed.len() {
        // No concurrent writer now: pending == committed.
        ctx.read_blocks(&mut hs, one.ino, b, 1, &mut out);
        let c = one.model.committed[b].load(Ordering::SeqCst);
        let p = one.model.pending[b].load(Ordering::SeqCst);
        if c != p {
            out.push(Mismatch { op: "verify", block: Some(b as u64), detail: format!("committed {c} != pending {p}") });
        }
    }
    out
}

/// Multi-handle mode, after the join: the file is the block region and then
/// every appended record exactly once and whole, in some order. Read in 64
/// KiB pieces with a bit set of the records seen (no whole-file buffer).
fn verify_appends(ctx: &Ctx) -> Vec<Mismatch> {
    const PIECE: u64 = 64 << 10;
    let one = ctx.one.as_ref().expect("multi-handle context");
    let counts: Vec<u64> = one.appends.iter().map(|c| c.load(Ordering::SeqCst)).collect();
    let total: u64 = counts.iter().sum();
    let base = ctx.cfg.file_bytes;
    let mut out = Vec::new();
    let size = match ctx.fs.test_getattr(one.ino) {
        Ok(a) => a.size,
        Err(e) => return vec![mm("append", format!("getattr: {e:?}"))],
    };
    if size != base + total * RECORD as u64 {
        out.push(mm("append", format!("size {size}, want {base} + {total} records")));
    }
    let mut seen = vec![0u64; (counts.len() * MAX_APPENDS as usize).div_ceil(64)];
    let mut found = 0u64;
    let mut off = base;
    while off < size && out.len() < 50 {
        let want = (size - off).min(PIECE);
        let piece = match h::handle_read(&ctx.fs, one.ino, off, want as u32) {
            DataResult::Ok(d) if d.len() as u64 == want => d,
            DataResult::Ok(d) => {
                out.push(mm("append", format!("short read at {off}: {} of {want}", d.len())));
                break;
            }
            DataResult::Error(e) => {
                out.push(mm("append", format!("read at {off}: errno {e}")));
                break;
            }
        };
        for (i, r) in piece.chunks(RECORD).enumerate() {
            let at = off + (i * RECORD) as u64;
            if r.len() != RECORD {
                out.push(mm("append", format!("part of a record at {at}")));
                continue;
            }
            let t = u64::from_le_bytes(r[..8].try_into().unwrap());
            let k = u64::from_le_bytes(r[8..16].try_into().unwrap());
            if t as usize >= counts.len() || k >= counts[t as usize] {
                out.push(mm("append", format!("record ({t}, {k}) at {at}: not an appended record")));
                continue;
            }
            if r != append_record(ctx.cfg.seed, t, k) {
                out.push(mm("append", format!("record ({t}, {k}) at {at}: not whole")));
                continue;
            }
            let bit = t as usize * MAX_APPENDS as usize + k as usize;
            if seen[bit / 64] & (1 << (bit % 64)) != 0 {
                out.push(mm("append", format!("record ({t}, {k}) at {at}: twice")));
                continue;
            }
            seen[bit / 64] |= 1 << (bit % 64);
            found += 1;
        }
        off += want;
        ctx.progress.tick();
    }
    if found != total {
        out.push(mm("append", format!("{found} of {total} records found")));
    }
    out
}

/// Many-files mode, after the join: the names of every directory equal the
/// model, every name resolves to the model inode, and every file has the model
/// size and content.
fn verify_namespace(ctx: &Ctx, models: &[ThreadModel]) -> Vec<Mismatch> {
    let dirs = ctx.dirs.as_ref().expect("many-files context");
    let mut out = Vec::new();
    let mut hs = Hists::new();
    let mut all_dirs: Vec<u64> = dirs.per_thread.clone();
    all_dirs.push(dirs.shared);
    for dir in all_dirs {
        let mut want: BTreeMap<String, &Ent> = BTreeMap::new();
        for m in models {
            for ((d, name), ent) in &m.files {
                if *d == dir {
                    want.insert(name.clone(), ent);
                }
            }
        }
        let have: BTreeSet<String> = match h::handle_readdir(&ctx.fs, dir, 0) {
            ReaddirResult::Ok(v) => v.into_iter().map(|e| e.2).filter(|n| n != "." && n != "..").collect(),
            ReaddirResult::Error(e) => {
                out.push(mm("namespace", format!("readdir dir {dir}: errno {e}")));
                continue;
            }
        };
        ctx.progress.tick();
        let want_names: BTreeSet<String> = want.keys().cloned().collect();
        for n in want_names.difference(&have) {
            out.push(mm("namespace", format!("{n}: in the model, missing from readdir of dir {dir}")));
        }
        for n in have.difference(&want_names) {
            out.push(mm("namespace", format!("{n}: in readdir of dir {dir}, not in the model")));
        }
        for (name, ent) in want {
            match ctx.lookup(&mut hs, dir, &name, &mut out) {
                Some((ino, size)) => {
                    if ino != ent.ino {
                        out.push(mm("namespace", format!("{name}: lookup gave ino {ino}, model {}", ent.ino)));
                    }
                    if size != (ent.len * BLOCK) as u64 {
                        out.push(mm("namespace", format!("{name}: size {size}, model {}", ent.len * BLOCK)));
                    }
                }
                None => {
                    out.push(mm("namespace", format!("{name}: lookup in dir {dir} gave ENOENT, model ino {}", ent.ino)));
                    continue;
                }
            }
            if ent.len == 0 {
                continue;
            }
            let fh = match ctx.open_fh(&mut hs, ent.ino) {
                Ok(fh) => fh,
                Err(m) => {
                    out.push(mm("namespace", format!("{name}: open {}", m.detail)));
                    continue;
                }
            };
            ctx.read_ent(&mut hs, ent, &name, 0, ent.len, &mut out);
            ctx.release_fh(&mut hs, ent.ino, fh, &mut out);
        }
    }
    out
}

struct Report {
    mode: Mode,
    dirty_total: usize,
    hists: Hists,
    commit: CommitHists,
    ops: usize,
    max_inflight: usize,
    /// The virtual time at the end of the workers (a run on the manual clock).
    virtual_time: Option<Duration>,
}

fn run(cfg: Config) -> Outcome {
    run_with(cfg, RunRig::default())
}

/// What a run has beyond its `Config` (the SC6 tests, Plan 71-09): the
/// tuning and a backend of the engine store of a run on the manual clock,
/// and two hooks of the final stage.
#[derive(Default)]
struct RunRig {
    /// The tuning of the engine store (default: `Tuning::default()`).
    tuning: Option<storage_engine::Tuning>,
    /// The backend of the engine store (default: the directory backend).
    backend: Option<Arc<dyn slicefs::Backend>>,
    /// Runs after the workers end and before the stop of the commit loop
    /// (so before its last commit), on the thread of the run.
    before_final: Option<BeforeFinal>,
    /// Runs after the commit loop ended and before the check of the data.
    after_final: Option<AfterFinal>,
}

/// The hook of `RunRig::before_final`: the file system and the manual clock
/// of the run.
type BeforeFinal = Box<dyn FnOnce(&SliceFsFilesystem, &Arc<ManualClock>) + Send>;
/// The hook of `RunRig::after_final`.
type AfterFinal = Box<dyn FnOnce(&SliceFsFilesystem) + Send>;

/// The `App` of a run on the manual clock `m`: `common::manual_app` with
/// the tuning and the backend of `rig`.
fn manual_app_of(m: &Arc<ManualClock>, rig: &RunRig) -> slicefs::App {
    let mut b = common::builder(slicefs::Config::default())
        .tuning(rig.tuning.clone().unwrap_or_default())
        .clock(Arc::clone(m) as Arc<dyn Clock>)
        .file_sync(slicefs::FileSync::Skip);
    if let Some(backend) = &rig.backend {
        b = b.backend(Arc::clone(backend));
    }
    b.build().unwrap()
}

fn run_with(cfg: Config, mut rig: RunRig) -> Outcome {
    let syncs_at_start = storage::syncs_on_this_thread();
    start_deadlock_watchdog();
    let progress = Progress::new();
    let _watchdog = stall_watchdog(cfg.watchdog, cfg.seed, progress.clone());
    chunk_store::lock_stats::reset();
    let dir = TempDir::new().unwrap();
    let manual = (!cfg.real_time).then(ManualClock::new);
    if let Some(m) = &manual {
        let _ = progress.clock.set(Arc::clone(m));
    }
    let mut fs = match &manual {
        Some(m) => common::new_fs_on(&manual_app_of(m, &rig), dir.path(), cfg.wal.clone()),
        None => new_fs(dir.path(), cfg.wal.clone()),
    };
    // The rule for dropped steps is set before the file system is shared.
    if let Some(f) = cfg.step_fallback {
        fs.set_step_policy(slicefs::step_policy::policy_of(f));
    }
    let clock = fs.clock();
    if let Some(m) = &manual {
        assert!(std::ptr::addr_eq(Arc::as_ptr(&clock), Arc::as_ptr(m)), "the file system of the run is not on its ManualClock");
    }
    let _ = progress.busy.set(fs.busy_counters());
    progress.tick();
    // The forced-drop knobs of the long run (`Config::from_env`); off by default.
    if cfg.drop_every > 0 {
        fs.test_drop_every(cfg.drop_every);
    }
    if cfg.dirty_limit_kib > 0 {
        fs.test_set_dirty_limit(cfg.dirty_limit_kib << 10);
    }
    let gate = fs.commit_gate();
    let (one, dirs) = match cfg.mode {
        Mode::OneFile | Mode::MultiHandle => {
            let ino = match h::handle_create(&fs, ROOT, "one-file", S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
                CreateResult::Ok(ino, fh, _) => {
                    assert!(
                        matches!(
                            h::handle_setattr(&fs, ino, None, None, None, Some(cfg.file_bytes), Some(fh), None, None),
                            AttrResult::Ok(_)
                        ),
                        "seed={} setattr size",
                        cfg.seed
                    );
                    assert!(matches!(h::handle_release(&fs, ino, fh), EmptyResult::Ok), "seed={} release", cfg.seed);
                    ino
                }
                CreateResult::Error(e) => panic!("seed={} create errno {e}", cfg.seed),
            };
            let blocks = (cfg.file_bytes as usize) / BLOCK;
            assert!(blocks.is_multiple_of(STRIPE), "file size must be a multiple of a stripe");
            let appends = (0..cfg.threads).map(|_| AtomicU64::new(0)).collect();
            (Some(OneFile { model: FileModel::new(blocks), ino, appends }), None)
        }
        Mode::ManyFiles => {
            let shared = mkdir(&fs, ROOT, "shared", cfg.seed);
            let per_thread = (0..cfg.threads).map(|t| mkdir(&fs, ROOT, &format!("t{t}"), cfg.seed)).collect();
            (None, Some(Dirs { shared, per_thread }))
        }
    };
    progress.tick();
    if cfg.fsync_loop {
        assert!(cfg.mode == Mode::OneFile && cfg.threads >= 2 && !cfg.serialize && !cfg.real_time && cfg.ops_per_thread == usize::MAX);
        let wave_ops = cfg.threads - 1 + FsyncWave::quota(0);
        let total = Duration::from_secs(cfg.secs.expect("SC4 virtual deadline")).as_nanos();
        assert_eq!(total % OP_TIME.as_nanos(), 0);
        assert_eq!((total / OP_TIME.as_nanos()) % wave_ops as u128, 0, "whole waves must fit the global virtual deadline");
    }
    let ctx = Ctx {
        fs,
        _dir: dir,
        gate,
        serial: Mutex::new(()),
        cfg: cfg.clone(),
        one,
        dirs,
        inflight: AtomicUsize::new(0),
        max_inflight: AtomicUsize::new(0),
        deadline: cfg.secs.map(|s| clock.now() + Duration::from_secs(s)),
        clock,
        manual,
        halt: AtomicBool::new(false),
        ops_done: AtomicUsize::new(0),
        progress,
        syncs: AtomicU64::new(0),
        fsync_overlaps: AtomicUsize::new(0),
        write_inflight: AtomicUsize::new(0),
        fsync_inflight: AtomicUsize::new(0),
        fsync_write_overlaps: AtomicUsize::new(0),
        fsync_wave: cfg.fsync_loop.then(|| FsyncWave::new(cfg.threads)),
    };
    println!(
        "STRESS seed={} mode={} threads={} serialize={} ops_per_thread={} secs={}",
        cfg.seed,
        cfg.mode.name(),
        cfg.threads,
        cfg.serialize,
        if cfg.secs.is_some() { "timed".to_string() } else { cfg.ops_per_thread.to_string() },
        cfg.secs.map_or("-".to_string(), |s| s.to_string()),
    );
    let setup_steps = ctx.fs.busy_counters().snapshot();
    let mut total = Hists::new();
    let mut mismatches = Vec::new();
    let mut models = Vec::new();
    let stop = StopSignal::with_clock(Arc::clone(&ctx.clock));
    let mut commit = CommitHists::new();
    let mut dirty_total = 0;
    let mut virtual_time = None;
    // The commit loop has ended (set by the commit thread before its track ends).
    let loop_done = AtomicBool::new(false);
    std::thread::scope(|s| {
        // The strict-gate rule (D-16): on the commit and worker threads, a
        // cell or stripe taken outside a gate hold panics in a debug build.
        // Setup and the final verify run on this thread, without it.
        let (tracked_tx, tracked) = mpsc::channel::<()>();
        let committer = s.spawn(|| {
            chunk_store::sync::rank::require_gate(true);
            let _track = stop.track("stress commit loop");
            drop(tracked_tx);
            let syncs = storage::syncs_on_this_thread();
            let r = ctx.commit_loop(&stop);
            // With the track still held (see the clock driver of the final
            // stage below).
            loop_done.store(true, Ordering::SeqCst);
            ctx.syncs.fetch_add(storage::syncs_on_this_thread() - syncs, Ordering::SeqCst);
            r
        });
        // The commit loop has its track before the first op moves the clock,
        // so its first commit is at `commit_every`. (An error: it ended first.)
        let _ = tracked.recv();
        ctx.progress.set_stage(Stage::Workers);
        let handles: Vec<_> = (0..cfg.threads)
            .map(|t| {
                let ctx = &ctx;
                s.spawn(move || {
                    chunk_store::sync::rank::require_gate(true);
                    let syncs = storage::syncs_on_this_thread();
                    let mut hs = Hists::new();
                    let w = match ctx.cfg.mode {
                        Mode::OneFile => ctx.worker_one_file(t, &mut hs),
                        Mode::ManyFiles => ctx.worker_many_files(t, &mut hs),
                        Mode::MultiHandle => ctx.worker_multi_handle(t, &mut hs),
                    };
                    ctx.syncs.fetch_add(storage::syncs_on_this_thread() - syncs, Ordering::SeqCst);
                    (hs, w)
                })
            })
            .collect();
        // Join every worker first: the commit thread must be stopped even if
        // a worker panicked, or the scope would wait for it forever.
        let joined: Vec<_> = handles.into_iter().map(|j| j.join()).collect();
        dirty_total = ctx.fs.test_dirty_total();
        virtual_time = ctx.manual.as_ref().map(|m| m.now());
        ctx.progress.set_stage(Stage::FinalCommit);
        if let (Some(hook), Some(m)) = (rig.before_final.take(), &ctx.manual) {
            hook(&ctx.fs, m);
        }
        stop.stop();
        if let Some(m) = &ctx.manual {
            // SC6 / D-21: the workers have ended, so no op moves the manual
            // clock now. A wait of the last commit on a busy store (an upload
            // wait of its sync, a pause of its busy retry) needs the clock:
            // move it until the commit loop has ended. The end is the flag
            // that the loop sets while it still has its track, not the end of
            // the thread: after the track ends, nothing holds the clock, and
            // the steps would reach the bound in the real time that the
            // thread takes to exit (seen under load). A commit thread that
            // panicked sets no flag, but it is finished. The bound is above
            // the stall limit of the retry plus its last try. `virtual_time`
            // was read before.
            let (start, bound) = (m.now(), 3 * ctx.fs.stall_limit());
            while !loop_done.load(Ordering::SeqCst) && !committer.is_finished() {
                assert!(m.now() - start < bound, "seed={}: the last commit did not end in {bound:?} of the clock: {}; {}", cfg.seed, ctx.progress.describe(), m.describe());
                m.advance(FINAL_STEP);
            }
        }
        let (ch, cm) = committer.join().expect("commit thread panicked");
        if let Some(hook) = rig.after_final.take() {
            hook(&ctx.fs);
        }
        ctx.progress.tick();
        ctx.progress.set_stage(Stage::Verify);
        commit = ch;
        mismatches.extend(cm);
        for j in joined {
            let (hs, w) = j.expect("worker panicked");
            total.add(&hs);
            mismatches.extend(w.mismatches);
            models.extend(w.model);
        }
    });
    // No slice wait of the run reached its limit: each ended at its event
    // (see the clock-wait table of plan 56-05). The shortest end of a slot
    // wait in a mount is the hand-back of its park (`SLOT_YIELD`).
    if let Some(t) = virtual_time {
        let limit = slicefs_cli::retry::SLOT_YIELD;
        assert!(
            t < limit,
            "seed={}: the virtual time of the run ({t:?}) reached the hand-back of a slot wait in a mount (SLOT_YIELD, {limit:?}); see the clock-wait table of plan 56-05",
            cfg.seed
        );
    }
    match cfg.mode {
        Mode::OneFile => mismatches.extend(verify_files(&ctx)),
        Mode::ManyFiles => mismatches.extend(verify_namespace(&ctx, &models)),
        Mode::MultiHandle => {
            mismatches.extend(verify_files(&ctx));
            mismatches.extend(verify_appends(&ctx));
        }
    }
    // A run on the manual clock makes no disk sync: its App says
    // `FileSync::Skip`, for the journal too. The watchdog counts real time
    // from the last step, and on the manual clock the store setup and each
    // commit pass hold every worker: with disk syncs, such a window follows
    // the disk of the host, and under load it took 30 s and more (the abort
    // of .planning/debug/69-stress-harness-abort.md). The count covers the
    // threads of the run (this one, the workers and the commit thread), not
    // a background thread of the store; the store backend of the App skips
    // its syncs too.
    let syncs = ctx.syncs.load(Ordering::SeqCst) + (storage::syncs_on_this_thread() - syncs_at_start);
    if !cfg.real_time {
        assert_eq!(syncs, 0, "seed={}: the run on the manual clock made {syncs} disk syncs; its App says FileSync::Skip", cfg.seed);
    }
    let ops = ctx.ops_done.load(Ordering::SeqCst);
    let max_inflight = ctx.max_inflight.load(Ordering::SeqCst);
    Outcome {
        ctx,
        models,
        mismatches,
        report: Report { mode: cfg.mode, dirty_total, hists: total, commit, ops, max_inflight, virtual_time },
        setup_steps,
    }
}

// ---- report ----------------------------------------------------------------

fn us(v: u64) -> f64 {
    v as f64 / 1000.0
}

fn row(name: &str, h: &Histogram<u64>) {
    println!(
        "op={} n={} p50_us={:.1} p99_us={:.1} p999_us={:.1} max_us={:.1}",
        name,
        h.len(),
        us(h.value_at_quantile(0.50)),
        us(h.value_at_quantile(0.99)),
        us(h.value_at_quantile(0.999)),
        us(h.max())
    );
}

fn print_report(r: &Report) {
    println!("report mode={} (closed loop: no coordinated-omission correction)", r.mode.name());
    for (name, h) in KIND_NAMES.iter().zip(&r.hists.ops) {
        row(name, h);
    }
    row("gate_wait", &r.hists.gate_wait);
    row("gate_hold", &r.hists.gate_hold);
    row("commit_gate_wait", &r.commit.gate_wait);
    row("commit_hold", &r.commit.hold);
    row("commit_total", &r.commit.total);
    println!(
        "STRESS run mode={} ops={} commits={} virtual_ms={}",
        r.mode.name(),
        r.ops,
        r.commit.total.len(),
        r.virtual_time.map_or_else(|| "-".to_string(), |t| t.as_millis().to_string())
    );
    println!("max_inflight={}", r.max_inflight);
    if chunk_store::lock_stats::ENABLED {
        for st in chunk_store::lock_stats::snapshot().iter().filter(|s| s.count > 0) {
            println!(
                "lock site={} n={} wait_p50_us={:.1} wait_p99_us={:.1} wait_max_us={:.1} hold_p50_us={:.1} hold_p99_us={:.1} hold_max_us={:.1}",
                st.label,
                st.count,
                us(st.wait_p50_ns),
                us(st.wait_p99_ns),
                us(st.wait_max_ns),
                us(st.hold_p50_ns),
                us(st.hold_p99_ns),
                us(st.hold_max_ns)
            );
        }
    } else {
        println!("lock-stats off (build with --features lock-stats)");
    }
}

fn assert_clean(seed: u64, o: &Outcome) {
    for m in o.mismatches.iter().take(20) {
        println!("MISMATCH seed={seed} op={} block={:?} {}", m.op, m.block, m.detail);
    }
    assert!(o.mismatches.is_empty(), "seed={seed}: {} mismatches", o.mismatches.len());
}

// ---- tests -------------------------------------------------------------------

fn short_cfg(mode: Mode) -> Config {
    Config {
        mode,
        threads: 4,
        // Calibrated so the whole binary runs in a few seconds: fsync and
        // release cost tens of ms each in many-files mode.
        ops_per_thread: if mode == Mode::OneFile { 150 } else { 40 },
        secs: None,
        file_bytes: 4 << 20,
        seed: seed_from_env(),
        serialize: true,
        wal: WalConfig::PerOp,
        watchdog: Duration::from_secs(60),
        commit_every: COMMIT_EVERY,
        crash: false,
        drop_every: 0,
        step_fallback: None,
        dirty_limit_kib: 0,
        fsync_loop: false,
        real_time: false,
    }
}

/// The counters of the step fallback of the run (#655), for the report.
fn steps_line(o: &Outcome) -> String {
    let b = o.ctx.fs.busy_counters().snapshot();
    format!(
        "policy={} drop_every={} steps_dropped={} step_fallbacks={} step_tries={}",
        cfg_policy(&o.ctx.cfg),
        o.ctx.cfg.drop_every,
        b.steps_dropped,
        b.step_fallbacks,
        b.step_tries
    )
}

fn cfg_policy(cfg: &Config) -> String {
    cfg.step_fallback.map_or_else(|| "default".to_string(), |f| f.to_string())
}

fn check_short(cfg: &Config, o: &Outcome) {
    print_report(&o.report);
    println!("STRESS steps {}", steps_line(o));
    assert_clean(cfg.seed, o);
    assert!(o.report.ops > 0);
    // A counted run on the manual clock: one commit at each `commit_every`
    // of the virtual time of the ops, then the final one.
    let commits = o.report.commit.total.len();
    let want = (o.report.ops as u128 * OP_TIME.as_nanos() / cfg.commit_every.as_nanos()) as u64 + 1;
    // The busy tries of the store in the run (all busy retries; Plan 71-08
    // asked for the busy tries of the commits under real threads): facts.
    println!("STRESS commits mode={} ops={} commits={commits} want={want} store_busy_retries={}", cfg.mode.name(), o.report.ops, o.ctx.fs.store_busy_retries());
    assert_eq!(commits, want, "seed={}: the commits do not fall at each commit_every of virtual time", cfg.seed);
    assert!(commits >= 3, "seed={}: {commits} commits, want at least 2 in the run and the final one", cfg.seed);
    // Serialize on means one operation at a time: this proves the mode works.
    assert_eq!(o.report.max_inflight, 1, "seed={}: serialize is on, but ops overlapped", cfg.seed);
    assert!(
        o.report.dirty_total < DIRTY_BUDGET / 4,
        "seed={}: dirty total {} is near the budget",
        cfg.seed,
        o.report.dirty_total
    );
}

/// A timed run on the manual clock made `want` commit passes. Its `secs` is
/// a whole number of `commit_every`, so the clock stops at each
/// `commit_every` up to the deadline, the deadline too. A crash run makes no
/// pass in its last `commit_every` and no final one; another run makes the
/// final one after the stop.
///
/// Each pass stops all workers until it ends (about 1 s on a busy macOS
/// host), so each pass costs test time. With a `commit_every` of 250 ms in
/// each timed run, the binary took about 1.2 times as long as before the
/// manual clock (research_notes/stress-harness-ab). Thus only one-file mode
/// of `serialize_off_target` keeps 250 ms (5 passes), for the requests that
/// wait for a cut there. The other timed runs make about the passes of their
/// real-time runs of plan 56-05 (2 in many-files mode, 3 in multi-handle
/// mode, 1 in each mode of `crash_replay_matches_apply`).
fn check_timed(cfg: &Config, o: &Outcome, want: u64) {
    let commits = o.report.commit.total.len();
    println!("STRESS commits mode={} ops={} commits={commits} want={want}", cfg.mode.name(), o.report.ops);
    assert_eq!(commits, want, "seed={}: {commits} commit passes, want {want}; each pass stops all workers", cfg.seed);
}

#[test]
fn short_one_file() {
    let cfg = short_cfg(Mode::OneFile);
    let o = run(cfg.clone());
    check_short(&cfg, &o);
}

/// What a run with forced drops must show (#655, STEP-03): no EIO and no data
/// mismatch (`check_short` and `assert_clean`), and no call gave up
/// (`step_tries` is 0 with the fallback on). With `needs_steps`, the forced
/// drops did happen and the locked fallback ran.
fn check_fallback_run(cfg: &Config, o: &Outcome, needs_steps: bool) {
    check_short(cfg, o);
    let b = o.ctx.fs.busy_counters().snapshot();
    assert_eq!(b.step_tries, 0, "seed={}: a call gave up with the fallback on: {b:?}", cfg.seed);
    if needs_steps {
        assert!(b.steps_dropped > 0, "seed={}: the run dropped no step: {b:?}", cfg.seed);
        assert!(b.step_fallbacks > 0, "seed={}: no locked fallback step ran: {b:?}", cfg.seed);
    }
}

/// Every unlocked step is dropped (`drop_every` 1) while a writer, fsync and
/// release ops run on one file (#655, STEP-03). With the old rule, a stream
/// write met 16 dropped steps in a row and gave EIO (red on the code base,
/// `72-01-red-stress.log`). With the fallback, the locked step cannot be
/// dropped, so no op fails and the file stays right. One-file mode shares one
/// cell between its workers, so a run makes only a few steps (3 dropped and 2
/// locked in each of 12 runs on different seeds); the case asserts that at
/// least one step was dropped and one ran locked.
#[test]
fn short_one_file_drop_every_1() {
    let mut cfg = short_cfg(Mode::OneFile);
    cfg.drop_every = 1;
    let o = run(cfg.clone());
    check_fallback_run(&cfg, &o, true);
}

/// Real dropped and locked steps on ONE file, with a writer, fsync and release
/// mix, in a debug build (rank checker on) on the manual clock (#655,
/// STEP-03, T-72-15). Every unlocked step is dropped (`drop_every` 1) and the
/// fallback runs after one dropped step (`After(1)`). The dirty limit is 1 KiB
/// and the file the usual 4 MiB, so the writers' own over-limit steps (`rebase_cell`,
/// which never gives up and is not counted) are all dropped, the overlay
/// grows to the hard cap, and each write that passes it takes the counted
/// path: one dropped cap step, then a locked one. The case asserts that the
/// workers (not only the setup) made both kinds.
///
/// Why not `drop_every` 3 as before: there one step in three gets through, and
/// each such step frees at least 1 MiB, so the overlay never reached the cap
/// and the run made no counted step on one file (0 dropped, 0 locked in most
/// runs, `.planning/WINDOWS.md` entry 9). `short_many_files_drop_every_3_after_1`
/// covers the 1-in-3 mix.
#[test]
fn short_one_file_small_limit_drop_every_1_after_1() {
    let mut cfg = short_cfg(Mode::OneFile);
    cfg.drop_every = 1;
    cfg.step_fallback = Some(slicefs::StepFallback::After(1));
    cfg.dirty_limit_kib = 1;
    cfg.ops_per_thread = 100;
    let o = run(cfg.clone());
    check_fallback_run(&cfg, &o, true);
    let end = o.ctx.fs.busy_counters().snapshot();
    let (dropped, locked) = (end.steps_dropped - o.setup_steps.steps_dropped, end.step_fallbacks - o.setup_steps.step_fallbacks);
    println!("STRESS workers steps_dropped={dropped} step_fallbacks={locked}");
    assert!(dropped >= 3, "seed={}: the workers dropped {dropped} steps on one file, want 3 or more: {end:?}", cfg.seed);
    assert!(locked >= 3, "seed={}: the workers ran {locked} locked steps on one file, want 3 or more: {end:?}", cfg.seed);
}

/// The same drops and policy with many files: each op that creates a file and
/// writes it makes steps (the content check, the in-order step, the switch), so
/// a run drops about 10 steps and runs about 20 locked ones, under the rank
/// checker of a debug build. It asserts that both happened.
#[test]
fn short_many_files_drop_every_3_after_1() {
    let mut cfg = short_cfg(Mode::ManyFiles);
    cfg.drop_every = 3;
    cfg.step_fallback = Some(slicefs::StepFallback::After(1));
    let o = run(cfg.clone());
    check_fallback_run(&cfg, &o, true);
}

#[test]
fn short_many_files() {
    let cfg = short_cfg(Mode::ManyFiles);
    let o = run(cfg.clone());
    check_short(&cfg, &o);
}

/// The harness must be able to fail: a write and an unlink behind the model's
/// back are both reported.
#[test]
fn model_detects_planted_bug() {
    // File part: one thread, a short run, then one block changes behind the model.
    let mut cfg = short_cfg(Mode::OneFile);
    cfg.threads = 1;
    cfg.ops_per_thread = 30;
    let o = run(cfg.clone());
    assert_clean(cfg.seed, &o);
    let one = o.ctx.one.as_ref().unwrap();
    let block = 0usize;
    let v = one.model.committed[block].load(Ordering::SeqCst) + 7;
    let fh = match h::handle_open(&o.ctx.fs, one.ino, libc::O_RDWR) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("seed={} open errno {e}", cfg.seed),
    };
    let planted = block_bytes(cfg.seed, FILE_ID, block as u64, v);
    assert!(matches!(h::handle_write(&o.ctx.fs, fh, 0, &planted), WriteResult::Ok(_)));
    assert!(matches!(h::handle_release(&o.ctx.fs, one.ino, fh), EmptyResult::Ok));
    let found = verify_files(&o.ctx);
    assert_eq!(found.len(), 1, "seed={}: want one mismatch, got {found:?}", cfg.seed);
    assert_eq!(found[0].block, Some(block as u64), "seed={}: {found:?}", cfg.seed);

    // Namespace part: a live file is unlinked behind the model's back.
    let mut cfg = short_cfg(Mode::ManyFiles);
    cfg.threads = 1;
    cfg.ops_per_thread = 30;
    let mut o = run(cfg.clone());
    assert_clean(cfg.seed, &o);
    let dirs = o.ctx.dirs.as_ref().unwrap();
    let own = dirs.per_thread[0];
    if o.models[0].files.is_empty() {
        // Make sure one live file exists: create it and add it to the model.
        let name = "t0-planted".to_string();
        let ino = match h::handle_create(&o.ctx.fs, own, &name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
            CreateResult::Ok(ino, fh, _) => {
                assert!(matches!(h::handle_release(&o.ctx.fs, ino, fh), EmptyResult::Ok));
                ino
            }
            CreateResult::Error(e) => panic!("seed={} create errno {e}", cfg.seed),
        };
        o.models[0].files.insert((own, name), Ent { ino, ver: [0; MAX_BLOCKS], len: 0, fh: None });
        assert!(verify_namespace(&o.ctx, &o.models).is_empty(), "seed={}", cfg.seed);
    }
    let (dir, name) = o.models[0].files.keys().next().unwrap().clone();
    assert!(matches!(h::handle_unlink(&o.ctx.fs, dir, &name), EmptyResult::Ok));
    let found = verify_namespace(&o.ctx, &o.models);
    assert!(
        found.iter().any(|m| m.detail.contains(&name)),
        "seed={}: no mismatch names {name}: {found:?}",
        cfg.seed
    );

    // Append part: record (0, 0) is appended once more behind the model's back.
    let mut cfg = short_cfg(Mode::MultiHandle);
    cfg.threads = 1;
    cfg.ops_per_thread = 30;
    let o = run(cfg.clone());
    assert_clean(cfg.seed, &o);
    let ino = o.ctx.one.as_ref().unwrap().ino;
    let ap = match h::handle_open(&o.ctx.fs, ino, libc::O_RDWR | libc::O_APPEND) {
        OpenResult::Ok(fh, _) => fh,
        OpenResult::Error(e) => panic!("seed={} open errno {e}", cfg.seed),
    };
    assert!(matches!(h::handle_write(&o.ctx.fs, ap, 0, &append_record(cfg.seed, 0, 0)), WriteResult::Ok(_)));
    assert!(matches!(h::handle_release(&o.ctx.fs, ino, ap), EmptyResult::Ok));
    let found = verify_appends(&o.ctx);
    assert!(found.iter().any(|m| m.detail.contains("(0, 0)")), "seed={}: {found:?}", cfg.seed);
    assert!(verify_files(&o.ctx).is_empty(), "seed={}: the append changed the block region", cfg.seed);
}

/// The strict-gate rule catches a request that takes a cell with no gate
/// helper held (debug builds: the rank checker).
#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "taken without the commit gate")]
fn strict_gate_catches_a_request_without_the_gate() {
    struct Off;
    impl Drop for Off {
        fn drop(&mut self) {
            chunk_store::sync::rank::require_gate(false);
        }
    }
    let dir = TempDir::new().unwrap();
    let fs = new_fs(dir.path(), WalConfig::PerOp);
    let fh = match h::handle_create(&fs, ROOT, "f", S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
        CreateResult::Ok(_, fh, _) => fh,
        CreateResult::Error(e) => panic!("create errno {e}"),
    };
    // Declared after `fs`, so the rule is off again before `fs` drops.
    let _off = Off;
    chunk_store::sync::rank::require_gate(true);
    let _ = h::handle_write(&fs, fh, 0, b"x");
}

/// The real time that `a_watchdog_abort_prints_its_line_on_stderr` waits
/// for its child process to end.
const CHILD_LIMIT: Duration = Duration::from_secs(60);

/// The child of `a_watchdog_abort_prints_its_line_on_stderr` (with
/// `STRESS_WATCHDOG_CHILD` set): the watchdog of a run with a limit of zero,
/// so it aborts the process at once. The child runs under the output
/// capture of the test harness, as the suite does.
#[test]
fn watchdog_child() {
    if std::env::var_os("STRESS_WATCHDOG_CHILD").is_none() {
        return;
    }
    let progress = Progress::new();
    let _ = progress.clock.set(ManualClock::new());
    let _watchdog = stall_watchdog(Duration::ZERO, 7, progress);
    // The abort ends the process; the parent bounds the wait.
    loop {
        std::thread::park();
    }
}

/// An abort of the watchdog of a run prints its line on the standard error
/// of the process, also under the output capture of the test harness: the
/// line names the seed, the stage of the run and what the manual clock waits
/// for. (The abort of .planning/debug/69-stress-harness-abort.md came with
/// no text: the line went to the capture, and the abort lost it.)
#[test]
fn a_watchdog_abort_prints_its_line_on_stderr() {
    use std::os::unix::process::ExitStatusExt as _;
    let out_dir = TempDir::new().unwrap();
    let (out, err) = (out_dir.path().join("out"), out_dir.path().join("err"));
    let start = Instant::now();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "watchdog_child", "--test-threads", "1"])
        .env("STRESS_WATCHDOG_CHILD", "1")
        .env("RUST_BACKTRACE", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() >= CHILD_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the child did not end in {CHILD_LIMIT:?}; killed\n--- stderr\n{}", std::fs::read_to_string(&err).unwrap_or_default());
        }
        // real time: event poll: the end of a real child process
        std::thread::sleep(Duration::from_millis(20));
    };
    let text = format!(
        "status {status:?}\n--- stdout\n{}--- stderr\n{}",
        std::fs::read_to_string(&out).unwrap_or_default(),
        std::fs::read_to_string(&err).unwrap_or_default()
    );
    assert_eq!(status.signal(), Some(libc::SIGABRT), "the child ended by the abort of the watchdog: {text}");
    let want = "STRESS watchdog: no progress for 0 s, seed=7: stage Setup; no commit pass runs; 0 passes ended; busy counters none yet; clock at 0ns; not settled: []";
    let line = std::fs::read_to_string(&err).unwrap_or_default();
    assert!(line.contains(want), "the line of the watchdog is on the standard error of the child: {text}");
}

/// The long run, by hand (use `--release`). Env vars: see `Config::from_env`.
#[test]
#[cfg(feature = "extended-tests")]
fn long_run() {
    for mode in modes_from_env() {
        let cfg = Config::from_env(Config { mode, ..short_cfg(mode) });
        let o = run(cfg.clone());
        print_report(&o.report);
        println!("ops={} dirty_total={}", o.report.ops, o.report.dirty_total);
        println!("STRESS steps {}", steps_line(&o));
        assert_clean(cfg.seed, &o);
    }
}

/// Serialize off: the target of Phases 19-21, in the default suite since
/// Phase 19. All three modes, 4 threads, on the manual clock: each run lasts
/// `secs` of the clock of the run, that is `secs / OP_TIME` ops across the
/// threads (one-file and many-files 1 s, 250 ops; multi-handle 2 s, 500
/// ops). So each mode makes at least the ops of the real-time runs that
/// plan 56-05 measured (165, 196 and 450). One-file mode commits at each
/// 250 ms of virtual time (`check_timed`: 5 passes). In that mode the
/// workers waited for the commit gate for 1.8 to 4.1 s in each run with
/// 250 ms, and for about 1 ms with 1 s (research_notes/stress-harness-ab).
/// The test does not assert this wait: the wait is real time, and it
/// changes with the host. Many-files and multi-handle mode commit at each
/// virtual second: at the deadline, and also in the middle of the 2 s of
/// multi-handle mode, with ops after it. The cuts with ops after them in
/// many-files mode are in `crash_replay_matches_apply`. The files are small,
/// so the dirty total stays below the budget.
#[test]
fn serialize_off_target() {
    for mode in [Mode::OneFile, Mode::ManyFiles, Mode::MultiHandle] {
        let cfg = Config {
            threads: 4,
            ops_per_thread: usize::MAX,
            secs: Some(if mode == Mode::MultiHandle { 2 } else { 1 }),
            serialize: false,
            watchdog: Duration::from_secs(30),
            commit_every: if mode == Mode::OneFile { COMMIT_EVERY } else { Duration::from_secs(1) },
            ..short_cfg(mode)
        };
        let o = run(cfg.clone());
        print_report(&o.report);
        assert_clean(cfg.seed, &o);
        let want = match mode {
            Mode::OneFile => 5,
            Mode::ManyFiles => 2,
            Mode::MultiHandle => 3,
        };
        check_timed(&cfg, &o, want);
        assert!(o.report.dirty_total < DIRTY_BUDGET, "seed={}: dirty total {}", cfg.seed, o.report.dirty_total);
        assert!(o.report.max_inflight > 1, "seed={}: ops never overlapped", cfg.seed);
    }
}

/// SC4 of Phase 72 (#655, STEP-03), concurrent: on ONE file, seven workers
/// write and read while an eighth runs an fsync loop, at the same time
/// (serialize off), for 4 s of the manual clock (1000 ops), in a debug build
/// (rank checker on). Every unlocked step is dropped (`drop_every` 1, also the
/// steps of the fsyncs), the fallback runs after one dropped step (`After(1)`),
/// and the dirty limit is 64 KiB. No op may fail (no EIO), every block must
/// read back as the model says, no call may give up (`step_tries` 0), the
/// workers must drop steps and run locked ones, and fsyncs must run while
/// other requests run. The fsyncs keep the dirty cost low, so most counted
/// steps are the content check and the switch of the first writes (3 to 5
/// dropped and 4 to 5 locked in the runs of Plan 72-09); the fsync loop runs
/// about 650 dedicated fsyncs plus the writers' fsyncs. Wave quotas prevent
/// consuming the whole virtual deadline before another worker can run.
#[test]
fn serialize_off_one_file_writers_and_an_fsync_loop_with_forced_drops() {
    check_fsync_wave_forced_drops(seed_from_env());
}

#[test]
fn serialize_off_fsync_loop_replays_starvation_seed() {
    check_fsync_wave_forced_drops(1798800771114884198);
}

fn check_fsync_wave_forced_drops(seed: u64) {
    let cfg = Config {
        seed,
        threads: 8,
        ops_per_thread: usize::MAX,
        secs: Some(4),
        serialize: false,
        watchdog: Duration::from_secs(30),
        commit_every: Duration::from_secs(1),
        drop_every: 1,
        step_fallback: Some(slicefs::StepFallback::After(1)),
        dirty_limit_kib: 64,
        fsync_loop: true,
        ..short_cfg(Mode::OneFile)
    };
    let o = run(cfg.clone());
    print_report(&o.report);
    println!("STRESS steps {}", steps_line(&o));
    assert_clean(cfg.seed, &o);
    check_timed(&cfg, &o, 5);
    let end = o.ctx.fs.busy_counters().snapshot();
    let (dropped, locked, gave_up) = (
        end.steps_dropped - o.setup_steps.steps_dropped,
        end.step_fallbacks - o.setup_steps.step_fallbacks,
        end.step_tries - o.setup_steps.step_tries,
    );
    let fsyncs = o.report.hists.ops[Kind::Fsync as usize].len();
    let overlapped = o.ctx.fsync_overlaps.load(Ordering::SeqCst);
    println!(
        "STRESS fsync-loop workers steps_dropped={dropped} step_fallbacks={locked} step_tries={gave_up} fsyncs={fsyncs} fsyncs_with_other_ops={overlapped} max_inflight={}",
        o.report.max_inflight
    );
    assert_eq!(gave_up, 0, "seed={}: a call gave up with the fallback on", cfg.seed);
    assert!(dropped > 0, "seed={}: the workers dropped no step", cfg.seed);
    assert!(locked > 0, "seed={}: the workers ran no locked step", cfg.seed);
    assert!(fsyncs > 0, "seed={}: the fsync loop ran no fsync", cfg.seed);
    assert!(overlapped > 0, "seed={}: no fsync ran while another request ran", cfg.seed);
    assert!(o.report.max_inflight > 1, "seed={}: ops never overlapped", cfg.seed);
    assert_eq!(o.report.ops, 1000, "seed={}: exactly the old global op budget", cfg.seed);
    assert_eq!(o.ctx.ops_done.load(Ordering::SeqCst), 1000, "seed={}: virtual admissions", cfg.seed);
    assert_eq!(o.report.virtual_time, Some(Duration::from_secs(4)), "seed={}: exact virtual deadline", cfg.seed);
    assert!(o.report.hists.ops[Kind::Write as usize].len() > 0, "seed={}: no writes", cfg.seed);
    assert!(o.report.hists.ops[Kind::Read as usize].len() > 0, "seed={}: no reads", cfg.seed);
    let mutation_overlaps = o.ctx.fsync_write_overlaps.load(Ordering::SeqCst);
    println!("STRESS fsync-write request overlaps={mutation_overlaps}");
    assert!(mutation_overlaps > 0, "seed={}: no actual fsync/write request overlap", cfg.seed);
}

/// A scheduler regression independent of host timing: the old global budget
/// admits 1000 cheap fsyncs by worker 0 before workers 1..7 start. The new
/// wave contract forces their reserved admissions even when that same worker
/// reaches the rendezvous first. No barriers are located inside handlers.
#[test]
fn fsync_wave_prevents_virtual_budget_monopoly() {
    let budget = 1000;
    // Old admission algorithm permits this sequential schedule.
    let mut old_used = [0; 8];
    let mut remaining = budget;
    for count in &mut old_used {
        while remaining > 0 {
            *count += 1;
            remaining -= 1;
        }
    }
    assert_eq!(old_used, [1000, 0, 0, 0, 0, 0, 0, 0]);
    let wave = FsyncWave::new(8);
    let counts: [AtomicUsize; 8] = std::array::from_fn(|_| AtomicUsize::new(0));
    std::thread::scope(|s| {
        let (started_tx, started_rx) = mpsc::channel();
        let wave = &wave;
        let counts = &counts;
        s.spawn(move || {
            started_tx.send(()).unwrap();
            for _ in 0..50 {
                assert!(wave.begin(|| true));
                counts[0].fetch_add(FsyncWave::quota(0), Ordering::SeqCst);
            }
        });
        started_rx.recv().unwrap();
        // No other lane is even spawned yet; t0 cannot eat the budget.
        assert_eq!(counts[0].load(Ordering::SeqCst), 0);
        for (lane, count) in counts.iter().enumerate().skip(1) {
            s.spawn(move || {
                for _ in 0..50 {
                    assert!(wave.begin(|| true));
                    count.fetch_add(FsyncWave::quota(lane), Ordering::SeqCst);
                }
            });
        }
    });
    let counts = counts.map(|c| c.into_inner());
    assert_eq!(counts, [650, 50, 50, 50, 50, 50, 50, 50]);
    assert_eq!(counts.iter().sum::<usize>(), budget);
}

/// A create, a write and a release at the root, after the run. The run has
/// joined the commit thread, so no cut comes after these requests: the log
/// after the last cut has their records, whatever the time of the last cut
/// of the run was (#549). On the manual clock the last cut of the run is at
/// one `commit_every` before the deadline, and the requests of the workers
/// in that last `commit_every` come after it. But the seed picks the kinds
/// of these requests, and not each kind writes a record (a read writes
/// none). These requests always write records, whatever the seed is.
fn after_the_last_cut(fs: &SliceFsFilesystem, seed: u64) {
    let (ino, fh) = match h::handle_create(fs, ROOT, "after-the-last-cut", S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("seed={seed} create after the last cut: errno {e}"),
    };
    let data = block_bytes(seed, ino, 0, 1);
    match h::handle_write(fs, fh, 0, &data) {
        WriteResult::Ok(n) if n as usize == data.len() => {}
        WriteResult::Ok(n) => panic!("seed={seed} write after the last cut: {n} of {}", data.len()),
        WriteResult::Error(e) => panic!("seed={seed} write after the last cut: errno {e}"),
    }
    assert!(matches!(h::handle_release(fs, ino, fh), EmptyResult::Ok), "seed={seed} release after the last cut");
}

/// ROADMAP Phase 19 criterion 5: after a crash, replay of the write log of
/// a serialize-off run gives the state the run applied (names, inode numbers
/// of creates, sizes, content, link counts, mtime and ctime). Each run is on
/// the manual clock and lasts `secs` (1 s) of the clock of the run, that is
/// `secs / OP_TIME` ops (250) across the threads. The commit thread cuts the
/// log once, in the middle of the run (`commit_every` 500 ms, see
/// `check_timed`): it makes no cut in the last `commit_every` before the
/// deadline, so the log holds the second half of the run. The
/// workers release every handle at the end, as a client would. Then the
/// file system is dropped with no commit and no shutdown, and the store is
/// loaded and replayed. The seed picks the kinds of the requests after the
/// last cut, and some kinds write no record, so the test adds requests that
/// always write records after the run (`after_the_last_cut`).
#[test]
fn crash_replay_matches_apply() {
    for mode in [Mode::ManyFiles, Mode::OneFile] {
        let cfg = Config {
            threads: 4,
            ops_per_thread: usize::MAX,
            secs: Some(1),
            serialize: false,
            watchdog: Duration::from_secs(30),
            commit_every: Duration::from_millis(500),
            crash: true,
            ..short_cfg(mode)
        };
        let o = run(cfg.clone());
        assert_clean(cfg.seed, &o);
        check_timed(&cfg, &o, 1);
        let Outcome { ctx: Ctx { fs, _dir: dir, .. }, .. } = o;
        after_the_last_cut(&fs, cfg.seed);
        let records = common::log_len(&fs, dir.path());
        assert!(records > 0, "seed={} mode={}: the log after the last cut is empty", cfg.seed, mode.name());
        let live = common::dump(&fs);
        drop(fs); // a crash: no commit, no destroy (the journal lock and the lease go with the drop)
        let replayed = common::dump(&common::reload_and_replay(dir.path()));
        println!("STRESS crash replay mode={} records={records} entries={}", mode.name(), live.len());
        if replayed != live {
            for d in common::first_differences(&live, &replayed, 5) {
                println!("DIFF seed={} mode={} {d}", cfg.seed, mode.name());
            }
            panic!("seed={} mode={}: replay after the crash differs from the live state", cfg.seed, mode.name());
        }
    }
}

// ---- spikes S3, S5, S6, S7 (Phase 18): by hand, one test alone per run ----------
//
// The lock recorder is process-global, so each spike test runs alone
// (`-- --ignored --exact <name>`) and calls `lock_stats::reset()` before it
// measures. All of them are ignored tests, so the suite and CI never run them.

#[cfg(feature = "extended-tests")]
const MIB: usize = 1 << 20;
#[cfg(feature = "extended-tests")]
const MIB_BLOCKS: usize = MIB / BLOCK;

/// A comma list from the environment, every value in `lo..=hi`.
#[cfg(feature = "extended-tests")]
fn env_list(name: &str, default: &str, lo: u64, hi: u64) -> Vec<u64> {
    let s = std::env::var(name).unwrap_or_else(|_| default.to_string());
    let v: Vec<u64> = s
        .split(',')
        .map(|p| p.trim().parse().unwrap_or_else(|_| panic!("{name} must be numbers in {lo}..={hi}, comma separated")))
        .collect();
    assert!(!v.is_empty(), "{name} is empty");
    for x in &v {
        assert!((lo..=hi).contains(x), "{name} values must be in {lo}..={hi}, got {x}");
    }
    v
}

/// A context for the spike tests: no mode, no models; the file system, the
/// gate and the harness mutex only.
#[cfg(feature = "extended-tests")]
fn spike_ctx(serialize: bool, seed: u64, threads: usize, wal: WalConfig) -> Ctx {
    spike_ctx_with(serialize, seed, threads, wal, metadata::refs::options())
}

/// `spike_ctx` with chunk store options.
#[cfg(feature = "extended-tests")]
fn spike_ctx_with(serialize: bool, seed: u64, threads: usize, wal: WalConfig, opts: chunk_store::Options) -> Ctx {
    let dir = TempDir::new().unwrap();
    let fs = common::new_fs_with_options(dir.path(), wal.clone(), opts);
    let gate = fs.commit_gate();
    let fs_clock = fs.clock();
    Ctx {
        fs,
        _dir: dir,
        gate,
        serial: Mutex::new(()),
        cfg: Config {
            mode: Mode::OneFile,
            threads,
            ops_per_thread: usize::MAX,
            secs: None,
            file_bytes: 0,
            seed,
            serialize,
            wal,
            watchdog: Duration::from_secs(60),
            commit_every: COMMIT_EVERY,
            crash: false,
            drop_every: 0,
            step_fallback: None,
            dirty_limit_kib: 0,
            fsync_loop: false,
                real_time: true,
        },
        one: None,
        dirs: None,
        inflight: AtomicUsize::new(0),
        max_inflight: AtomicUsize::new(0),
        clock: fs_clock,
        manual: None,
        deadline: None,
        halt: AtomicBool::new(false),
        ops_done: AtomicUsize::new(0),
        progress: Progress::new(),
        syncs: AtomicU64::new(0),
        fsync_overlaps: AtomicUsize::new(0),
        write_inflight: AtomicUsize::new(0),
        fsync_inflight: AtomicUsize::new(0),
        fsync_write_overlaps: AtomicUsize::new(0),
        fsync_wave: None,
    }
}

/// Create an empty file; the inode and the open handle.
#[cfg(feature = "extended-tests")]
fn create_file(fs: &SliceFsFilesystem, parent: u64, name: &str, seed: u64) -> (u64, u64) {
    match h::handle_create(fs, parent, name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR) {
        CreateResult::Ok(ino, fh, _) => (ino, fh),
        CreateResult::Error(e) => panic!("seed={seed} create {name} errno {e}"),
    }
}

/// Peak resident set of this process in MiB. `ru_maxrss` is KiB on Linux and
/// bytes on macOS; this is the one place that knows.
#[cfg(feature = "extended-tests")]
fn peak_rss_mib() -> u64 {
    // SAFETY: getrusage writes one rusage struct; zeroed is a valid value for it.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    assert_eq!(rc, 0, "getrusage failed");
    let raw = ru.ru_maxrss as u64;
    if cfg!(target_os = "macos") {
        raw >> 20
    } else {
        raw >> 10
    }
}

/// Peak resident set of this process in MiB from the `VmHWM:` line of
/// `/proc/self/status` (kB). Linux only; `None` on other systems.
#[cfg(feature = "extended-tests")]
fn vmhwm_mib() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb >> 10)
}

/// S7 memory diagnosis. `mem_now` gives the allocator numbers of
/// `alloc_tune::stats` (live heap and free kept by malloc) and `VmRSS`,
/// `RssAnon`, `RssFile` of `/proc/self/status` (0 where there is none), all
/// in MiB. `None` where the allocator gives no numbers.
#[cfg(feature = "extended-tests")]
mod s7mem {
    use slicefs_cli::alloc_tune;

    #[derive(Clone, Copy, Default)]
    pub struct Mem {
        pub live: u64,
        pub free: u64,
        pub mmap: u64,
        pub rss: u64,
        pub anon: u64,
        pub file: u64,
    }

    fn status_mib(status: &str, key: &str) -> u64 {
        status.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) >> 10
    }

    pub fn mem_now() -> Option<Mem> {
        let a = alloc_tune::stats()?;
        let st = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        Some(Mem {
            live: a.live_bytes >> 20,
            free: a.free_bytes >> 20,
            mmap: a.mmap_bytes >> 20,
            rss: status_mib(&st, "VmRSS:"),
            anon: status_mib(&st, "RssAnon:"),
            file: status_mib(&st, "RssFile:"),
        })
    }

    /// Sample `mem_now` every 50 ms of the clock of `stop` until the stop
    /// (which wakes it at once); the sample with the most live heap and the
    /// sample with the most RSS. `None` at once when the allocator gives no
    /// numbers.
    pub fn sample(stop: &slicefs::stop::StopSignal) -> Option<(Mem, Mem)> {
        let (mut by_live, mut by_rss) = (mem_now()?, Mem::default());
        while !stop.wait(std::time::Duration::from_millis(50)) {
            let m = mem_now()?;
            if m.live > by_live.live {
                by_live = m;
            }
            if m.rss > by_rss.rss {
                by_rss = m;
            }
        }
        Some((by_live, by_rss))
    }

    /// One `S7 heap` line: the two peak samples, then the state now.
    pub fn print(peaks: Option<(Mem, Mem)>) {
        let (Some((pl, pr)), Some(now)) = (peaks, mem_now()) else { return };
        println!(
            "S7 heap peak_live_mib={} rss_at_peak_live_mib={} peak_rss_sample_mib={} live_at_peak_rss_mib={} anon_at_peak_rss_mib={} file_at_peak_rss_mib={} \
             end_live_mib={} end_mmap_mib={} end_malloc_free_mib={} end_rss_mib={} end_anon_mib={} end_file_mib={}",
            pl.live, pl.rss, pr.rss, pr.live, pr.anon, pr.file, now.live, now.mmap, now.free, now.rss, now.anon, now.file
        );
    }
}

fn ms(v: u64) -> f64 {
    v as f64 / 1_000_000.0
}

#[cfg(feature = "extended-tests")]
fn print_first(label: &str, seed: u64, found: &[Mismatch]) {
    for m in found.iter().take(20) {
        println!("{label} MISMATCH seed={seed} op={} block={:?} {}", m.op, m.block, m.detail);
    }
}

// ---- S3: store lock contention ----------------------------------------------

/// 1 MiB of seeded bytes for thread `t`, the base of every write of that thread.
#[cfg(feature = "extended-tests")]
fn s3_base(seed: u64, t: usize) -> Vec<u8> {
    let mut v = Vec::with_capacity(MIB);
    for b in 0..MIB_BLOCKS as u64 {
        v.extend_from_slice(&block_bytes(seed, t as u64 + 1, b, 1));
    }
    v
}

/// The 1 MiB of write `i` of thread `t`: the base with an 8-byte stamp in each
/// 4 KiB, so every chunk of every write differs (no dedup shortcut) and the
/// read phase can rebuild the expected bytes without holding the file.
#[cfg(feature = "extended-tests")]
fn s3_fill(base: &[u8], seed: u64, t: usize, i: u64, buf: &mut Vec<u8>) {
    buf.clear();
    buf.extend_from_slice(base);
    let k0 = splitmix(seed ^ splitmix(((t as u64) << 32) ^ i));
    for k in 0..MIB_BLOCKS {
        let stamp = splitmix(k0 ^ k as u64).to_le_bytes();
        buf[k * BLOCK..k * BLOCK + 8].copy_from_slice(&stamp);
    }
}

#[cfg(feature = "extended-tests")]
struct S3Out {
    write_mb_s: f64,
    read_mb_s: f64,
    max_inflight: usize,
    mismatches: Vec<Mismatch>,
    gate_wait: Histogram<u64>,
}

/// One N of S3: a fresh file system, N files with one handle each, a write
/// phase and a read phase. Throughput is the bytes of a phase over the
/// longest time any thread spent inside the wrapped calls (the buffer fill and
/// the compare are not counted).
#[cfg(feature = "extended-tests")]
fn s3_one(n: usize, file_mib: u64, serialize: bool, seed: u64) -> S3Out {
    // Safe subset: every file keeps at most 4 MiB dirty, and N x 4 MiB stays
    // below the dirty budget, so no write takes another file's state out.
    assert!(n * (4 << 20) < DIRTY_BUDGET, "S3 n={n} leaves the safe subset (dirty budget)");
    let ctx = spike_ctx(serialize, seed, n, WalConfig::PerOp);
    ctx.fs.test_set_dirty_limit(4 << 20);
    let files: Vec<(u64, u64)> = (0..n).map(|t| create_file(&ctx.fs, ROOT, &format!("s3-{t}"), seed)).collect();
    chunk_store::lock_stats::reset();
    let barrier = Barrier::new(n);
    let mut gate_wait = hist();
    let mut mismatches = Vec::new();
    let (mut w_max, mut r_max) = (Duration::ZERO, Duration::ZERO);
    std::thread::scope(|s| {
        let joins: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(t, &(ino, fh))| {
                let (ctx, barrier) = (&ctx, &barrier);
                s.spawn(move || {
                    let base = s3_base(seed, t);
                    let mut buf = Vec::with_capacity(MIB);
                    let mut hs = Hists::new();
                    let mut out: Vec<Mismatch> = Vec::new();
                    let (mut w_busy, mut r_busy) = (Duration::ZERO, Duration::ZERO);
                    barrier.wait();
                    for i in 0..file_mib {
                        s3_fill(&base, seed, t, i, &mut buf);
                        let t0 = Instant::now();
                        let r = ctx.gated(&mut hs, Kind::Write, || h::handle_write(&ctx.fs, fh, i * MIB as u64, &buf));
                        w_busy += t0.elapsed();
                        match r {
                            WriteResult::Ok(k) if k as usize == MIB => {}
                            WriteResult::Ok(k) => out.push(mm("write", format!("short write {k} of {MIB} at MiB {i}"))),
                            WriteResult::Error(e) => out.push(errno_mismatch("write", e)),
                        }
                        if out.len() >= 20 {
                            break;
                        }
                    }
                    barrier.wait();
                    for i in 0..file_mib {
                        let t0 = Instant::now();
                        let r = ctx.gated(&mut hs, Kind::Read, || h::handle_read(&ctx.fs, ino, i * MIB as u64, MIB as u32));
                        r_busy += t0.elapsed();
                        match r {
                            DataResult::Ok(d) => {
                                s3_fill(&base, seed, t, i, &mut buf);
                                if d != buf {
                                    out.push(Mismatch {
                                        op: "read",
                                        block: Some(i),
                                        detail: format!("thread {t}: 1 MiB at MiB {i} differs from the model"),
                                    });
                                }
                            }
                            DataResult::Error(e) => out.push(errno_mismatch("read", e)),
                        }
                        if out.len() >= 20 {
                            break;
                        }
                    }
                    if let EmptyResult::Error(e) = ctx.gated(&mut hs, Kind::Release, || h::handle_release(&ctx.fs, ino, fh)) {
                        out.push(errno_mismatch("release", e));
                    }
                    (hs, out, w_busy, r_busy)
                })
            })
            .collect();
        for j in joins {
            let (hs, out, w, r) = j.join().expect("S3 worker panicked");
            gate_wait.add(&hs.gate_wait).unwrap();
            mismatches.extend(out);
            w_max = w_max.max(w);
            r_max = r_max.max(r);
        }
    });
    let total_mib = (n as u64 * file_mib) as f64;
    S3Out {
        write_mb_s: total_mib / w_max.as_secs_f64().max(1e-9),
        read_mb_s: total_mib / r_max.as_secs_f64().max(1e-9),
        max_inflight: ctx.max_inflight.load(Ordering::SeqCst),
        mismatches,
        gate_wait,
    }
}

/// S3 (D-08): N threads, each on its own file and handle, no namespace ops
/// after setup. MB here are MiB. Run once without and once with
/// `--features lock-stats`; the MB/s of the second pass include the cost of
/// the recorder, so take MB/s from the first pass and lock rows from the second.
#[test]
#[cfg(feature = "extended-tests")]
fn s3_store_lock() {
    let threads = env_list("S3_THREADS", "1,2,4,8", 1, 15);
    let file_mib = env_num("S3_FILE_MIB", 256, 1, 4096);
    let serialize = env_num("S3_SERIALIZE", 0, 0, 1) == 1;
    let seed = seed_from_env();
    let _watchdog = watchdog(Duration::from_secs(30 * 60), seed);
    let on = if chunk_store::lock_stats::ENABLED { "on" } else { "off" };
    println!("S3 seed={seed} file_mib={file_mib} serialize={serialize} lock_stats={on} MB=MiB");
    let mut bad = 0;
    for &n in &threads {
        let n = n as usize;
        let o = s3_one(n, file_mib, serialize, seed);
        println!(
            "S3 n={n} lock_stats={on} write_mb_s={:.1} read_mb_s={:.1} max_inflight={} mismatches={} serialize={serialize}",
            o.write_mb_s,
            o.read_mb_s,
            o.max_inflight,
            o.mismatches.len()
        );
        print!("S3 n={n} ");
        row("gate_wait", &o.gate_wait);
        if chunk_store::lock_stats::ENABLED {
            const SITES: [&str; 6] = ["store", "io", "readers", "file_cell", "wal", "wal_writer"];
            for st in chunk_store::lock_stats::snapshot().iter().filter(|s| s.count > 0 && SITES.contains(&s.label)) {
                println!(
                    "S3 n={n} lock site={} count={} wait_p50_us={:.1} wait_p99_us={:.1} wait_max_us={:.1} hold_p50_us={:.1} hold_p99_us={:.1} hold_max_us={:.1}",
                    st.label,
                    st.count,
                    us(st.wait_p50_ns),
                    us(st.wait_p99_ns),
                    us(st.wait_max_ns),
                    us(st.hold_p50_ns),
                    us(st.hold_p99_ns),
                    us(st.hold_max_ns)
                );
            }
        }
        print_first(&format!("S3 n={n}"), seed, &o.mismatches);
        bad += o.mismatches.len();
    }
    assert_eq!(bad, 0, "seed={seed}: S3 found {bad} mismatches (with serialize={serialize})");
}

// ---- S5: commit gate fairness -------------------------------------------------

/// The p50, p99 and max of a histogram in ms, as `max=<x> p99=<x> p50=<x> n=<n>`.
#[cfg(feature = "extended-tests")]
fn tail_ms(h: &Histogram<u64>) -> String {
    format!(
        "max={:.1} p99={:.1} p50={:.1} n={}",
        ms(h.max()),
        ms(h.value_at_quantile(0.99)),
        ms(h.value_at_quantile(0.50)),
        h.len()
    )
}

/// S5 (D-08), measured on the current code: a store with `S5_FILES` files, a
/// commit every 1 s, and 4 threads that hold the gate shared for long times.
/// What counts is the wait of a NEW shared holder while a commit is active: the
/// std `RwLock` queues readers behind a waiting writer.
#[test]
#[cfg(feature = "extended-tests")]
fn s5_gate_fairness() {
    let files = env_num("S5_FILES", 78_000, 1, 1_000_000) as usize;
    let secs = env_num("S5_SECS", 30, 1, 600);
    let holds = env_list("S5_HOLD_MS", "50,200,500", 1, 10_000);
    let seed = seed_from_env();
    let setup_wd = watchdog(Duration::from_secs(300 + files as u64 / 50), seed);
    let ctx = spike_ctx(false, seed, 1, WalConfig::PerOp);
    let setup = Instant::now();
    let dirs: Vec<u64> = (0..100).map(|d| mkdir(&ctx.fs, ROOT, &format!("d{d}"), seed)).collect();
    let work = mkdir(&ctx.fs, ROOT, "work", seed);
    for i in 0..files {
        let (ino, fh) = create_file(&ctx.fs, dirs[i % 100], &format!("f{i}"), seed);
        assert!(matches!(h::handle_release(&ctx.fs, ino, fh), EmptyResult::Ok), "seed={seed} release");
    }
    assert!(timed_commit(&ctx.fs, &ctx.gate).expect("setup commit").is_some(), "the setup commit runs");
    println!("S5 setup files={files} secs={:.1}", setup.elapsed().as_secs_f64());
    drop(setup_wd);
    let _watchdog = watchdog(Duration::from_secs(secs + 120), seed);

    let stop = AtomicBool::new(false);
    let commit_active = AtomicBool::new(false);
    let longest_hold = AtomicU64::new(0);
    let holds = &holds;
    let (mut commit_h, mut commit_errs, mut active_h, mut idle_h) = (CommitHists::new(), Vec::new(), hist(), hist());
    let mut op_errs = Vec::new();
    std::thread::scope(|s| {
        let (ctx, stop, commit_active, longest_hold) = (&ctx, &stop, &commit_active, &longest_hold);
        // Holders: the gate shared for a long time, then a short pause.
        for k in 0..4usize {
            s.spawn(move || {
                let mut i = k;
                while !stop.load(Ordering::SeqCst) {
                    let hold = Duration::from_millis(holds[i % holds.len()]);
                    i += 1;
                    let g = ctx.gate.read().unwrap_or_else(|e| e.into_inner());
                    let t = Instant::now();
                    // spike S5 (by hand): the real hold time of the gate that the harness measures
                    std::thread::sleep(hold);
                    longest_hold.fetch_max(ns(t.elapsed()), Ordering::SeqCst);
                    drop(g);
                    // spike S5 (by hand): the pause of the gate holder between its real hold times
                    std::thread::sleep(Duration::from_millis(2));
                }
            });
        }
        // Real ops: small files through the wrapper, so each commit has work.
        let ops = s.spawn(move || {
            let mut hs = Hists::new();
            let mut errs: Vec<Mismatch> = Vec::new();
            let data = block_bytes(seed, 1, 0, 1);
            let mut i = 0u64;
            while !stop.load(Ordering::SeqCst) {
                let name = format!("w{i}");
                i += 1;
                let r = ctx.gated(&mut hs, Kind::Create, || {
                    h::handle_create(&ctx.fs, work, &name, S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR)
                });
                let (ino, fh) = match r {
                    CreateResult::Ok(ino, fh, _) => (ino, fh),
                    CreateResult::Error(e) => {
                        errs.push(errno_mismatch("create", e));
                        break;
                    }
                };
                if !matches!(ctx.gated(&mut hs, Kind::Write, || h::handle_write(&ctx.fs, fh, 0, &data)), WriteResult::Ok(_)) {
                    errs.push(mm("write", format!("{name} failed")));
                }
                if !matches!(ctx.gated(&mut hs, Kind::Release, || h::handle_release(&ctx.fs, ino, fh)), EmptyResult::Ok) {
                    errs.push(mm("release", format!("{name} failed")));
                }
                // spike S5 (by hand): the pace of the write load
                std::thread::sleep(Duration::from_millis(5));
            }
            errs
        });
        // The commit thread: every 1 s, a sync first, then the timed commit.
        let committer = s.spawn(move || {
            let mut ch = CommitHists::new();
            let mut errs: Vec<Mismatch> = Vec::new();
            'outer: loop {
                let t0 = Instant::now();
                while t0.elapsed() < Duration::from_secs(1) {
                    if stop.load(Ordering::SeqCst) {
                        break 'outer;
                    }
                    // spike S5 (by hand): the pace of the timed commit (one each second of real time)
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = ctx.fs.content().sync();
                commit_active.store(true, Ordering::SeqCst);
                let r = timed_commit(&ctx.fs, &ctx.gate);
                commit_active.store(false, Ordering::SeqCst);
                match r {
                    Ok(Some(t)) => {
                        ch.gate_wait.saturating_record(ns(t.gate_wait));
                        ch.hold.saturating_record(ns(t.hold));
                        ch.total.saturating_record(ns(t.total));
                    }
                    Ok(None) => errs.push(mm("commit", "no commit: the file system is shut down".to_string())),
                    Err(e) => errs.push(mm("commit", format!("{e:?}"))),
                }
            }
            (ch, errs)
        });
        // The probe: a new shared acquire every 10 ms, tagged by the flag at its start.
        let probe = s.spawn(move || {
            let (mut active, mut idle) = (hist(), hist());
            while !stop.load(Ordering::SeqCst) {
                let was_active = commit_active.load(Ordering::SeqCst);
                let t = Instant::now();
                let g = ctx.gate.read().unwrap_or_else(|e| e.into_inner());
                let waited = ns(t.elapsed());
                drop(g);
                if was_active { &mut active } else { &mut idle }.saturating_record(waited);
                // spike S5 (by hand): the pace of the probe that measures the real wait of the gate
                std::thread::sleep(Duration::from_millis(10));
            }
            (active, idle)
        });
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(secs) {
            // spike S5 (by hand): the load runs for its real time
            std::thread::sleep(Duration::from_millis(50));
        }
        stop.store(true, Ordering::SeqCst);
        (commit_h, commit_errs) = committer.join().expect("commit thread panicked");
        (active_h, idle_h) = probe.join().expect("probe thread panicked");
        op_errs = ops.join().expect("ops thread panicked");
    });
    println!(
        "S5 platform={} files={files} commits={} commit_gate_wait_ms p50={:.1} max={:.1} commit_hold_ms p50={:.1} max={:.1} commit_total_ms p50={:.1} max={:.1}",
        std::env::consts::OS,
        commit_h.total.len(),
        ms(commit_h.gate_wait.value_at_quantile(0.5)),
        ms(commit_h.gate_wait.max()),
        ms(commit_h.hold.value_at_quantile(0.5)),
        ms(commit_h.hold.max()),
        ms(commit_h.total.value_at_quantile(0.5)),
        ms(commit_h.total.max())
    );
    println!(
        "S5 new_reader_wait_ms commit_active {} idle {} longest_hold_ms={:.1}",
        tail_ms(&active_h),
        tail_ms(&idle_h),
        ms(longest_hold.load(Ordering::SeqCst))
    );
    println!("S5 note: use the commit_active max; p50/p99 include time after the gate is released");
    commit_errs.extend(op_errs);
    print_first("S5", seed, &commit_errs);
    assert!(commit_errs.is_empty(), "seed={seed}: S5 had {} errors", commit_errs.len());
    assert!(!commit_h.total.is_empty(), "seed={seed}: no commit ran in {secs} s");
}

// ---- S6 in process (macOS numbers, no mount) ------------------------------------

/// S6 in process (D-09, macOS): small files with a timed fsync per file, for
/// the three WAL strategies, two interleaved passes. No FUSE: the cost of
/// SliceFS only.
#[test]
#[cfg(feature = "extended-tests")]
fn s6_small_fsync() {
    let files = env_num("S6_FILES", 2000, 10, 20_000) as usize;
    let seed = seed_from_env();
    let _watchdog = watchdog(Duration::from_secs(30 * 60), seed);
    let strategies: [(&str, WalConfig); 3] = [
        ("per-op", WalConfig::PerOp),
        ("flush-on-fsync", WalConfig::FlushOnFsync),
        ("periodic", WalConfig::Periodic { interval_secs: 5 }),
    ];
    println!("S6 seed={seed} files={files} bytes=4096 note: in process, no FUSE: SliceFS cost only");
    for pass in 1..=2 {
        for (name, wal) in &strategies {
            let ctx = spike_ctx(false, seed, 1, wal.clone());
            let dir = mkdir(&ctx.fs, ROOT, "s6", seed);
            let mut hs = Hists::new();
            let t0 = Instant::now();
            for i in 0..files {
                let data = block_bytes(seed, 1, i as u64, 1);
                let (ino, fh) = match ctx.gated(&mut hs, Kind::Create, || {
                    h::handle_create(&ctx.fs, dir, &format!("f{i}"), S_IFREG | 0o644, 0o022, 501, 20, libc::O_RDWR)
                }) {
                    CreateResult::Ok(ino, fh, _) => (ino, fh),
                    CreateResult::Error(e) => panic!("seed={seed} create errno {e}"),
                };
                assert!(matches!(ctx.gated(&mut hs, Kind::Write, || h::handle_write(&ctx.fs, fh, 0, &data)), WriteResult::Ok(_)));
                assert!(matches!(ctx.gated(&mut hs, Kind::Fsync, || h::handle_fsync(&ctx.fs, ino, fh)), EmptyResult::Ok));
                assert!(matches!(ctx.gated(&mut hs, Kind::Release, || h::handle_release(&ctx.fs, ino, fh)), EmptyResult::Ok));
            }
            let wall = t0.elapsed().as_secs_f64();
            let f = &hs.ops[Kind::Fsync as usize];
            println!(
                "S6 wal={name} pass={pass} files={files} fsyncs_per_s_fsync_only={:.1} files_per_s_wall={:.1} fsync_p50_ms={:.2} fsync_p99_ms={:.2} fsync_max_ms={:.2} wall_s={wall:.1}",
                // fsync_only = n / sum(fsync times); wall = n / (create+write+fsync+release).
                // Same two definitions as scripts/docker-linux-test/s6-smallfsync.sh.
                files as f64 / (f.mean() * f.len() as f64 / 1e9),
                files as f64 / wall,
                ms(f.value_at_quantile(0.5)),
                ms(f.value_at_quantile(0.99)),
                ms(f.max())
            );
        }
    }
    println!("S6 note: in process, no FUSE: SliceFS cost only");
}

// ---- S7: dirty-budget baseline ----------------------------------------------------

/// S7 (D-08), the dirty-budget baseline: `S7_THREADS` writer threads
/// (1..=64, default 4), each with its own big file, the bigwrite random-write mix, peak RSS against the cap. The cap is
/// NOT asserted (a baseline); the model check is. The model is one version per
/// 4 KiB block, so no file bytes are held. `S7_SERIALIZE` (default 1) selects
/// the serialized form or the parallel form. `S7_FLUSHER=1` (plan 20-07) is
/// the flusher form: serialize off, the flusher thread runs, and each write
/// goes through `throttle_write` before the gate. It asserts VmHWM <= CAP_MIB
/// on Linux when the writer count is at most `pool::DEFAULT_WORKERS_MAX` (the
/// counts that the default worker count can give, phase 21 [Step limit]).
/// Above that count the S7 line shows the result and nothing is asserted.
#[test]
#[cfg(feature = "extended-tests")]
fn s7_budget_baseline() {
    // As the daemon does at start (`run_mount`), before the threads of S7 start.
    let mmap_threshold = slicefs_cli::alloc_tune::tune_at_start();
    // As `run_mount` does at start (mount.rs:1861): the `[pack]` sync lines and the commit timing lines print.
    // The flag is process-global: the guard puts it back at the end of S7 (also on a panic), so
    // another test of this binary does not print the lines after S7.
    struct LogSyncsReset(bool);
    impl Drop for LogSyncsReset {
        fn drop(&mut self) {
            chunk_store::LOG_SYNCS.store(self.0, Ordering::Relaxed);
        }
    }
    let _log_syncs = LogSyncsReset(chunk_store::LOG_SYNCS.swap(true, Ordering::Relaxed));
    let threads = env_num("S7_THREADS", 4, 1, 64) as usize;
    // CAP_MIB = Pm + F + R, rounded up to a multiple of 8 (B + N x W + O + F + R).
    // Inputs: Pm = 267 (largest VmHWM of 3 P_old and 3 P0 runs), Spread = 20,
    // F = 8 (one flusher step), R = max(16, ceil(Pm / 10), 2 x Spread) = 40.
    // The cap was fixed in plan 20-01 from P_old and P0 before the flusher
    // existed; do not change it to fit a later run (phase 20 runs/s7-wave0.log
    // and runs/s7-wave0-NOTES.md).
    const CAP_MIB: u64 = 320;
    let file_mib = env_num("S7_FILE_MIB", 1024, 4, 8192);
    let write_mib = env_num("S7_WRITE_MIB", 128, 2, 4096);
    let commit_secs = env_num("S7_COMMIT_SECS", 30, 1, 600);
    let flusher_on = env_num("S7_FLUSHER", 0, 0, 1) == 1;
    let serialize = !flusher_on && env_num("S7_SERIALIZE", 1, 0, 1) == 1;
    // The cap is a hard bar only at the writer counts the default worker count can give.
    let cap_checked = flusher_on && threads <= slicefs_cli::pool::DEFAULT_WORKERS_MAX;
    let seed = seed_from_env();
    let _watchdog = watchdog(Duration::from_secs(60 * 60), seed);
    // Serialize on is the Phase 18 baseline form. With serialize off the writers
    // run in parallel (Phase 19 removed the cross-file take-out). The flusher
    // form has serialize off.
    // `S7_STORE_WAIT_MS` made a slow background sync of the old store a busy
    // store (issue #170). The engine front has no store wait, so the value is
    // read, printed and ignored.
    let store_wait_ms = env_num("S7_STORE_WAIT_MS", 0, 0, 60_000);
    if store_wait_ms > 0 {
        eprintln!("S7_STORE_WAIT_MS is ignored: the engine front has no store wait");
    }
    let store_opts = metadata::refs::options();
    let ctx = spike_ctx_with(serialize, seed, threads, WalConfig::PerOp, store_opts);
    let files: Vec<(u64, u64)> = (0..threads).map(|t| create_file(&ctx.fs, ROOT, &format!("s7-{t}"), seed)).collect();
    let blocks = file_mib as usize * MIB_BLOCKS;
    let rss_start = peak_rss_mib();
    let max_dirty = AtomicUsize::new(0);
    let stop = StopSignal::with_clock(Arc::clone(&ctx.clock));
    // The sampler runs on the system clock, as the spike does.
    let mem_stop = StopSignal::new();
    let mut slowest = 0u64;
    let mut mismatches: Vec<Mismatch> = Vec::new();
    let mut commits = CommitHists::new();
    let mut rss_writes = 0;
    let mut models: Vec<Vec<u32>> = Vec::new();
    let mut mem_peaks = None;
    std::thread::scope(|s| {
        let (ctx, max_dirty) = (&ctx, &max_dirty);
        // Flusher form: the flusher runs in the scope. The guard stops it after
        // the check phase, or when the scope ends on a panic.
        let flusher_guard = flusher_on.then(|| StopFlusher(&ctx.fs));
        if flusher_on {
            s.spawn(|| flusher::run_flusher(&ctx.fs));
            let t = Instant::now();
            while !ctx.fs.test_flusher_running() {
                assert!(t.elapsed() < Duration::from_secs(10), "seed={seed}: the S7 flusher does not run");
                // real time: event poll: the flusher thread starts (no event; the filesystem gives only test_flusher_running)
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        let committer = s.spawn(|| ctx.commit_loop_every(&stop, Duration::from_secs(commit_secs), true));
        // Memory diagnosis: peak live heap and peak RSS during the write phase.
        let sampler = s.spawn(|| s7mem::sample(&mem_stop));
        // Stops the sampler also when a writer panics, so the scope join does not wait.
        let _mem_guard = StopOnDrop(&mem_stop);
        // Write phase: the whole file in 1 MiB writes, then the random mix.
        let writers: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(t, &(ino, fh))| {
                s.spawn(move || {
                    let fid = t as u64 + 1;
                    let mut hs = Hists::new();
                    let mut out: Vec<Mismatch> = Vec::new();
                    let mut ver = vec![0u32; blocks];
                    let mut rng = Rng(seed ^ ((t as u64 + 1) << 40));
                    let mut buf = Vec::with_capacity(MIB);
                    // One write of `n` blocks from block `first`: bump the versions, fill, write.
                    let put = |first: usize, n: usize, hs: &mut Hists, out: &mut Vec<Mismatch>, buf: &mut Vec<u8>, ver: &mut Vec<u32>| {
                        buf.clear();
                        #[allow(clippy::needless_range_loop, reason = "the index is also the block number; it must stay in range")]
                        for b in first..first + n {
                            ver[b] += 1;
                            buf.extend_from_slice(&block_bytes(seed, fid, b as u64, ver[b]));
                        }
                        // Flusher form: the throttle first, with no lock held (as in the
                        // FUSE write callback). Else the write pays at once (`handle_write`).
                        let admit = if flusher_on { ctx.fs.throttle_write() } else { Admit { pay: true } };
                        // Sample inside `gated`, after the write, while the harness mutex is held:
                        // no other write is changing a dirty count then.
                        // One request: a busy store makes the request try again with the
                        // gate released between the attempts (as in the FUSE write job).
                        let r = h::handle_write_retrying(&ctx.fs, || {
                            ctx.gated(hs, Kind::Write, || {
                                let r = h::handle_write_admitted(&ctx.fs, fh, (first * BLOCK) as u64, buf, 0, admit);
                                max_dirty.fetch_max(ctx.fs.test_dirty_total(), Ordering::SeqCst);
                                r
                            })
                        });
                        match r {
                            WriteResult::Ok(k) if k as usize == buf.len() => {}
                            WriteResult::Ok(k) => out.push(mm("write", format!("short write {k} of {}", buf.len()))),
                            WriteResult::Error(e) => out.push(errno_mismatch("write", e)),
                        }
                    };
                    for i in 0..file_mib as usize {
                        put(i * MIB_BLOCKS, MIB_BLOCKS, &mut hs, &mut out, &mut buf, &mut ver);
                    }
                    // One round: a 1 MiB write and 256 writes of 4 KiB, at random 4 KiB-aligned
                    // offsets; an fsync every 64 MiB of the mix (2 MiB per round).
                    for round in 0..write_mib / 2 {
                        if out.len() >= 20 {
                            break;
                        }
                        put(rng.below(blocks - MIB_BLOCKS + 1), MIB_BLOCKS, &mut hs, &mut out, &mut buf, &mut ver);
                        for _ in 0..MIB_BLOCKS {
                            put(rng.below(blocks), 1, &mut hs, &mut out, &mut buf, &mut ver);
                        }
                        if round % 32 == 31
                            && let EmptyResult::Error(e) = ctx.gated(&mut hs, Kind::Fsync, || h::handle_fsync(&ctx.fs, ino, fh))
                        {
                            out.push(errno_mismatch("fsync", e));
                        }
                    }
                    (hs.ops[Kind::Write as usize].max(), out, ver)
                })
            })
            .collect();
        for j in writers {
            let (slow, out, ver) = j.join().expect("S7 writer panicked");
            slowest = slowest.max(slow);
            mismatches.extend(out);
            models.push(ver);
        }
        rss_writes = peak_rss_mib();
        mem_stop.stop();
        mem_peaks = sampler.join().expect("S7 memory sampler panicked");
        s7mem::print(mem_peaks);
        // Check phase: every block of every file against its version.
        let checkers: Vec<_> = files
            .iter()
            .zip(models.iter())
            .enumerate()
            .map(|(t, (&(ino, fh), ver))| {
                s.spawn(move || {
                    let mut hs = Hists::new();
                    let mut out: Vec<Mismatch> = Vec::new();
                    for i in 0..file_mib as usize {
                        let r = ctx.gated(&mut hs, Kind::Read, || h::handle_read(&ctx.fs, ino, (i * MIB) as u64, MIB as u32));
                        let d = match r {
                            DataResult::Ok(d) if d.len() == MIB => d,
                            DataResult::Ok(d) => {
                                out.push(mm("read", format!("thread {t}: short read {} at MiB {i}", d.len())));
                                continue;
                            }
                            DataResult::Error(e) => {
                                out.push(errno_mismatch("read", e));
                                continue;
                            }
                        };
                        for j in 0..MIB_BLOCKS {
                            let b = i * MIB_BLOCKS + j;
                            if d[j * BLOCK..(j + 1) * BLOCK] != block_bytes(seed, t as u64 + 1, b as u64, ver[b])[..] {
                                out.push(Mismatch { op: "read", block: Some(b as u64), detail: format!("thread {t}: block differs from version {}", ver[b]) });
                                break;
                            }
                        }
                        if out.len() >= 20 {
                            break;
                        }
                    }
                    if let EmptyResult::Error(e) = ctx.gated(&mut hs, Kind::Release, || h::handle_release(&ctx.fs, ino, fh)) {
                        out.push(errno_mismatch("release", e));
                    }
                    out
                })
            })
            .collect();
        for j in checkers {
            mismatches.extend(j.join().expect("S7 checker panicked"));
        }
        drop(flusher_guard);
        stop.stop();
        let (ch, cm) = committer.join().expect("commit thread panicked");
        commits = ch;
        mismatches.extend(cm);
    });
    let peak = peak_rss_mib();
    let hwm = vmhwm_mib();
    let vmhwm = hwm.map_or_else(|| "na".to_string(), |v| v.to_string());
    let fl = ctx.fs.test_flusher_stats();
    let busy = ctx.fs.busy_counters().snapshot();
    println!(
        "S7 threads={threads} serialize={serialize} flusher={} cap_checked={cap_checked} file_mib={file_mib} write_mib={write_mib} store_wait_ms={store_wait_ms} peak_rss_mib={peak} vmhwm_mib={vmhwm} cap_mib={CAP_MIB} within_cap={} slowest_write_ms={:.1} rebase_steps={} max_dirty_mib={} rss_start_mib={rss_start} rss_after_writes_mib={rss_writes} commit_every_s={commit_secs} commits={} commit_hold_max_ms={:.1} commit_total_max_ms={:.1} commit_gate_wait_max_ms={:.1} flusher_passes={} flusher_steps={} flusher_published={} flusher_drops={} flusher_skips={} flusher_errors={} flusher_busy={} throttled={} throttle_timeouts={} throttle_wait_max_ms={} write_busy_retries={} \
         mmap_threshold={} heap_live_at_peak_rss_mib={} malloc_free_at_peak_rss_mib={} save_steps={} freed_bytes={} busy_slot_wait={} busy_step_wait={} busy_step_tries={} busy_request_deadline={} busy_gate_deadline={} busy_parked_queue_space={} busy_limit={} busy_steps_dropped={} busy_step_fallbacks={}",
        u8::from(flusher_on),
        peak <= CAP_MIB,
        ms(slowest),
        ctx.fs.test_rebase_count(),
        max_dirty.load(Ordering::SeqCst) >> 20,
        commits.total.len(),
        ms(commits.hold.max()),
        ms(commits.total.max()),
        ms(commits.gate_wait.max()),
        fl.passes,
        fl.steps,
        fl.published,
        fl.drops,
        fl.skips,
        fl.errors,
        fl.busy,
        fl.throttled,
        fl.timeouts,
        fl.max_wait_ms,
        ctx.fs.store_busy_retries(),
        mmap_threshold.map_or_else(|| "default".to_string(), |b| b.to_string()),
        mem_peaks.map_or_else(|| "na".to_string(), |(_, pr)| pr.live.to_string()),
        mem_peaks.map_or_else(|| "na".to_string(), |(_, pr)| pr.free.to_string()),
        fl.save_steps,
        fl.freed_bytes,
        busy.slot_wait,
        busy.step_wait,
        busy.step_tries,
        busy.request_deadline,
        busy.gate_deadline,
        busy.parked_queue_space,
        busy.busy_limit,
        busy.steps_dropped,
        busy.step_fallbacks
    );
    println!("S7 peak_rss_mib is the whole test process (getrusage), also the model and the check buffers");
    print_first("S7", seed, &mismatches);
    assert!(mismatches.is_empty(), "seed={seed}: S7 found {} mismatches", mismatches.len());
    if cap_checked {
        match hwm {
            Some(v) => assert!(v <= CAP_MIB, "seed={seed}: S7 flusher form: VmHWM {v} MiB is above the cap {CAP_MIB} MiB"),
            None => println!("S7 cap not checked: no VmHWM on this system"),
        }
    }
}

/// Stops the signal when it drops (also on a panic).
#[cfg(feature = "extended-tests")]
struct StopOnDrop<'a>(&'a StopSignal);

#[cfg(feature = "extended-tests")]
impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Stops the flusher of the S7 flusher form when it drops (also on a panic):
/// throttled writers then write and pay, and the scope join does not wait.
#[cfg(feature = "extended-tests")]
struct StopFlusher<'a>(&'a SliceFsFilesystem);

#[cfg(feature = "extended-tests")]
impl Drop for StopFlusher<'_> {
    fn drop(&mut self) {
        self.0.stop_flusher();
    }
}

// ---- SC6: a busy final commit of the harness (Plan 71-09, D-21) -------------

/// The name of the helper threads of the SC6 tests: only their pack writes
/// wait in the hold of [`HeldPacks`].
const SC6_HELPER: &str = "sc6 helper";
/// The stall limit of the file system of an SC6 run (the busy retry of a
/// commit gives up after it with no store progress).
const SC6_STALL: Duration = Duration::from_secs(7);
/// The engine stall of an SC6 run (`Tuning::slot_stall`): a commit that waits
/// for a slot ends busy after it. It is below `SC6_STALL`, so the retry of
/// the harness gets a busy try before its own stall limit.
const SC6_SLOT_STALL: Duration = Duration::from_secs(2);
/// In the busy-then-free test, the store is free this long (virtual time)
/// after the start of the final stage: after the first busy try of the last
/// commit, before the stall limit of its retry.
const SC6_FREE_AFTER: Duration = Duration::from_secs(4);
/// The real-time bound of an SC6 run (the stall watchdog of the run, which
/// aborts the process, is longer).
const SC6_RUN_BOUND: Duration = Duration::from_secs(60);
/// The real-time bound of the wait for both helpers in the hold.
const SC6_HELD_BOUND: Duration = Duration::from_secs(30);

/// SC6: the hold of the pack writes of the helper threads of a run (an
/// event, not the clock). The workers and the commit thread never wait in
/// it: the commit must wait in a stall wait of the engine (both upload slots
/// are full), not inside a held write (the busy-store rig rule of Plan
/// 71-01).
#[derive(Default)]
struct HeldPacks {
    hold: Mutex<bool>,
    changed: std::sync::Condvar,
    /// The writes that wait in the hold now (changed with the lock held).
    held: AtomicUsize,
}

impl HeldPacks {
    fn set(&self, on: bool) {
        *self.hold.lock().unwrap() = on;
        self.changed.notify_all();
    }

    /// The hold of a pack write of a helper thread.
    fn wait(&self) {
        if std::thread::current().name() != Some(SC6_HELPER) {
            return;
        }
        let mut on = self.hold.lock().unwrap();
        if !*on {
            return;
        }
        self.held.fetch_add(1, Ordering::SeqCst);
        self.changed.notify_all();
        // An event: the test or its guard ends the hold (`set(false)`).
        while *on {
            on = self.changed.wait(on).unwrap();
        }
        self.held.fetch_sub(1, Ordering::SeqCst);
    }

    /// Wait until `n` writes wait in the hold.
    fn wait_held(&self, n: usize) {
        let g = self.hold.lock().unwrap();
        // real time: event-wait: the helpers fill both upload slots (an event); the bound fails the test
        let (_g, timeout) = self.changed.wait_timeout_while(g, SC6_HELD_BOUND, |_| self.held.load(Ordering::SeqCst) < n).unwrap();
        assert!(!timeout.timed_out(), "the helpers did not fill both upload slots: {} held writes", self.held.load(Ordering::SeqCst));
    }
}

/// The directory backend of an SC6 run (no disk sync) with [`HeldPacks`] on
/// its pack writes.
struct HeldBackend(Arc<HeldPacks>);

impl slicefs::Backend for HeldBackend {
    fn scheme(&self) -> &str {
        slicefs::DirBackend.scheme()
    }

    fn home_key(&self, at: &slicefs::Location) -> Vec<u8> {
        slicefs::DirBackend.home_key(at)
    }

    fn connect(&self, at: &slicefs::Location, home: &Path) -> std::io::Result<slicefs::Parts> {
        let inner = slicefs::DirBackend.connect_with(at, home, storage::FileSync::Skip)?;
        Ok(slicefs::Parts { packs: Arc::new(HeldWrites { inner: inner.packs, hold: Arc::clone(&self.0) }), values: inner.values, scratch: inner.scratch })
    }
}

/// The packs of [`HeldBackend`].
struct HeldWrites {
    inner: Arc<dyn storage::SharedPacks>,
    hold: Arc<HeldPacks>,
}

impl storage::SharedPacks for HeldWrites {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: storage::PackName, data: &[u8]) -> storage::Result<()> {
        self.hold.wait();
        self.inner.write(name, data)
    }
    fn write_shared(&self, name: storage::PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.hold.wait();
        self.inner.write_shared(name, data)
    }
    fn read(&self, name: storage::PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[storage::PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        self.inner.snap_write(name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.snap_read(name, off, buf)
    }
    fn snap_copy(&self, name: storage::SnapName, to: &mut dyn FnMut(u64, &[u8]) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_copy(name, to)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.inner.snap_each(f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        self.inner.snap_remove(names)
    }
}

/// The busy store of an SC6 run: two helper threads put until each one
/// waits in a held upload, so both upload slots of the store wait.
#[derive(Default)]
struct Sc6Busy {
    packs: Arc<HeldPacks>,
    stop: Arc<AtomicBool>,
    helpers: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The busy tries and the slot waits of the store when it was made busy.
    tries_at: AtomicU64,
    slot_waits_at: AtomicU64,
    /// The manual clock of the run (set at the final stage), for the failure
    /// text of a run that does not end.
    clock: std::sync::OnceLock<Arc<ManualClock>>,
}

impl Sc6Busy {
    /// Hold the pack writes and start the helpers; return when both wait in
    /// the hold.
    fn start(&self, fs: &SliceFsFilesystem) {
        self.tries_at.store(fs.store_busy_retries(), Ordering::SeqCst);
        self.slot_waits_at.store(fs.busy_counters().snapshot().slot_wait, Ordering::SeqCst);
        self.packs.set(true);
        let mut helpers = self.helpers.lock().unwrap();
        for h in 0..2u64 {
            let (cs, stop) = (Arc::clone(fs.content()), Arc::clone(&self.stop));
            helpers.push(
                std::thread::Builder::new()
                    .name(SC6_HELPER.to_string())
                    .spawn(move || {
                        let mut n = 0u64;
                        while !stop.load(Ordering::SeqCst) {
                            // An error is a busy store: the loop looks at `stop` and goes on.
                            let _ = cs.put(&block_bytes(0x5c6, h + 1, n, 1));
                            n += 1;
                        }
                    })
                    .unwrap(),
            );
        }
        drop(helpers);
        self.packs.wait_held(2);
    }

    /// Stop the helpers, end the hold, and join the helpers (their uploads
    /// end: progress of the store).
    fn free(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.packs.set(false);
        for h in std::mem::take(&mut *self.helpers.lock().unwrap()) {
            h.join().expect("an sc6 helper panicked");
        }
    }

    /// What the final stage waits for: the held writes and the waits of the
    /// manual clock.
    fn describe(&self) -> String {
        let clock = self.clock.get().map_or_else(|| "the final stage did not start".to_string(), |m| m.describe());
        format!("held writes {}; {clock}", self.packs.held.load(Ordering::SeqCst))
    }

    /// The busy tries and the slot waits of `fs` since `start`.
    fn seen(&self, fs: &SliceFsFilesystem) -> (u64, u64) {
        (fs.store_busy_retries() - self.tries_at.load(Ordering::SeqCst), fs.busy_counters().snapshot().slot_wait - self.slot_waits_at.load(Ordering::SeqCst))
    }
}

impl Drop for Sc6Busy {
    fn drop(&mut self) {
        self.free();
    }
}

/// The run config of an SC6 test (a short many-files run on the manual
/// clock).
fn sc6_cfg() -> Config {
    Config { watchdog: 2 * SC6_RUN_BOUND, ..short_cfg(Mode::ManyFiles) }
}

/// The rig of an SC6 run: small packs, the engine stall `SC6_SLOT_STALL`,
/// the held backend of `busy`. At the final stage the stall limit of the
/// file system is `SC6_STALL` and the store is busy; with `free_after`, a
/// tracked loop of the clock frees it that long after.
fn sc6_rig(busy: &Arc<Sc6Busy>, free_after: Option<Duration>) -> RunRig {
    let (b, free) = (Arc::clone(busy), Arc::clone(busy));
    RunRig {
        tuning: Some(storage_engine::Tuning { pack_objects: 4, slot_stall: SC6_SLOT_STALL, ..storage_engine::Tuning::default() }),
        backend: Some(Arc::new(HeldBackend(Arc::clone(&busy.packs)))),
        before_final: Some(Box::new(move |fs, m| {
            let _ = b.clock.set(Arc::clone(m));
            fs.test_set_stall_limit(SC6_STALL);
            b.start(fs);
            if let Some(after) = free_after {
                let (m, b) = (Arc::clone(m), Arc::clone(&b));
                let t0 = m.now();
                let (tracked_tx, tracked) = mpsc::channel::<()>();
                std::thread::spawn(move || {
                    // The clock does not move while the loop frees the store.
                    let _track = m.track("the sc6 free of the store");
                    drop(tracked_tx);
                    while m.now() - t0 < after {
                        m.sleep(Duration::from_millis(100));
                    }
                    b.free();
                });
                // The final stage goes on when the clock tracks the loop (an
                // event: the channel disconnects).
                let _ = tracked.recv();
            }
        })),
        after_final: Some(Box::new(move |_| free.free())),
    }
}

/// Run `cfg` with `rig` on a thread of its own, with a real-time bound: a run
/// whose final commit waits for a clock that nobody moves fails the test at
/// the bound (the stall watchdog of the run would abort the process), with
/// `describe` (what the run waits for) in the failure text.
fn run_bounded(cfg: Config, rig: RunRig, describe: impl Fn() -> String) -> Outcome {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("sc6 run".to_string())
        .spawn(move || {
            let _ = tx.send(run_with(cfg, rig));
        })
        .unwrap();
    // real time: watchdog: the bound of a run that hangs in its final stage (SC6)
    match rx.recv_timeout(SC6_RUN_BOUND) {
        Ok(o) => o,
        Err(e) => panic!("the run did not end in {} s of real time ({e:?}): {}", SC6_RUN_BOUND.as_secs(), describe()),
    }
}

/// SC6 / D-21: the store is busy at the final stage of a harness run on the
/// manual clock (helpers hold both upload slots). The last commit of the
/// commit loop meets it: its pre-gate sync waits for a slot and ends busy at
/// `SC6_SLOT_STALL`, and the retry of the harness pauses. The store is free
/// `SC6_FREE_AFTER` after the start of the final stage, and the commit ends
/// with `Ok`. The run ends, its data check is clean, and the stall watchdog
/// does not fire. Before the fix of the final stage nobody moved the clock
/// after the workers ended, so the wait of the commit never ended.
#[test]
fn sc6_a_busy_final_commit_of_the_harness_ends_when_the_store_is_free() {
    let cfg = sc6_cfg();
    let busy = Arc::new(Sc6Busy::default());
    let o = run_bounded(cfg.clone(), sc6_rig(&busy, Some(SC6_FREE_AFTER)), || busy.describe());
    let (tries, slot_waits) = busy.seen(&o.ctx.fs);
    println!("SC6 final_commit=ok busy_tries={tries} slot_waits={slot_waits} commits={}", o.report.commit.total.len());
    check_short(&cfg, &o);
    assert!(tries >= 1 && slot_waits >= 1, "the last commit met no busy store: the test did not run the case ({tries} busy tries, {slot_waits} slot waits)");
}

/// SC6 / D-21: the store stays busy (no progress). The last commit of the
/// harness gives up at the stall limit of its retry with `MetaError::Busy`
/// (`GaveUp { why: Stalled }`); the run reports it as its one mismatch and
/// ends; the stall watchdog does not fire.
#[test]
fn sc6_a_final_commit_with_no_progress_ends_with_the_busy_error_at_the_stall() {
    let cfg = sc6_cfg();
    let busy = Arc::new(Sc6Busy::default());
    let o = run_bounded(cfg.clone(), sc6_rig(&busy, None), || busy.describe());
    let (tries, slot_waits) = busy.seen(&o.ctx.fs);
    for m in &o.mismatches {
        println!("MISMATCH op={} {}", m.op, m.detail);
    }
    println!("SC6 final_commit=busy busy_tries={tries} slot_waits={slot_waits} commits={}", o.report.commit.total.len());
    assert_eq!(o.mismatches.len(), 1, "the one mismatch is the last commit");
    let m = &o.mismatches[0];
    assert!(m.op == "commit" && m.detail.contains("gave up (Stalled)") && m.detail.contains("Busy"), "the last commit must end with the busy error at the stall: {}", m.detail);
    assert!(tries >= 2, "the retry made {tries} busy tries before its stall limit");
}

/// SC6 (R3-W4): the commit retry of the harness takes busy from the type of
/// the result (`MetaError::Busy`), not from the busy mark of the thread.
/// The cut site of a commit (Plan 71-04) takes the mark and gives
/// `MetaError::busy_unknown()`, so its busy result leaves no mark. Here the
/// attempt gives that result with the mark clear two times, then `Ok`: the
/// retry must try three times. With the rule of the mark the first result
/// goes back at once (`Done(Err)`).
#[test]
fn sc6_the_harness_commit_retry_retries_a_busy_result_that_left_no_mark() {
    let manual = ManualClock::new();
    let dir = TempDir::new().unwrap();
    let fs = common::new_fs_on(&common::manual_app(Arc::clone(&manual), storage_engine::Tuning::default()), dir.path(), WalConfig::PerOp);
    let mut n = 0;
    let r = manual.drive(Duration::from_millis(100), Duration::from_secs(30), || {
        commit_retry(&fs, || {
            n += 1;
            chunk_store::clear_store_busy();
            if n <= 2 { Err(MetaError::busy_unknown()) } else { Ok(None) }
        })
    });
    assert!(matches!(r, Retried::Done(Ok(None))), "a busy result with no mark must be tried again: {r:?} after {n} tries");
    assert_eq!(n, 3, "three tries");
}
