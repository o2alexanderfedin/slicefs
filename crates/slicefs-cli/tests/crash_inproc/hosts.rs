//! The two hosts of a round, on one store and one `ManualClock`.
//!
//! Host A is "mount-lite": the parts of `mount::start` for a branch writer,
//! from the public library, with no `ctl/` lock. `mount::start` makes a
//! private store host for its one root, which refuses a join, so two roots
//! of one host A cannot be two calls of it; and a halted host A does not let
//! go of its `ctl/` locks as a crashed process does. Two roots of host A
//! share one `App` and one fault: one halt stops both, as a crash of the
//! store process. Host B is the real `mount::start` on a copy of the journal
//! folder of A (the disk of A moved to B).

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use slicefs::{App, Clock, FileSync, HostPlaces, Location};
use slicefs_cli::filesystem::{DirtyConfig, SliceFsFilesystem};
use slicefs_cli::lease::{LeaseSetup, RenewThread};
use slicefs_cli::mount::{self, Started, StartArgs};
use slicefs_cli::stop::StopSignal;
use storage_engine::{HostIds, ManualClock, Tuning};

use crate::fault::{FaultBackend, HostFault};

/// The lease times of a round. A renewal is a durable store write, so the
/// renew time is long against the poll.
pub const RENEW: Duration = Duration::from_secs(10);
pub const POLL: Duration = Duration::from_secs(1);
pub const EXPIRE: Duration = Duration::from_secs(60);
/// The default commit interval of host A: far longer than a round, so host A
/// makes no timed commit in a round. A round that stops a commit gives a
/// short interval to `HostA::start_with`.
pub const COMMIT_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// The most virtual time of one clock-driven step of a round (the open of B,
/// the GC, a teardown).
pub const LIMIT: Duration = Duration::from_secs(10 * 60);
/// The real time that a teardown step waits for its helper before it moves
/// the clock by one `POLL`. A helper that ends at once costs nothing.
pub const TEARDOWN_PACE: Duration = Duration::from_millis(20);
/// The branch of every App of a round.
pub const BRANCH: &str = "crash";

/// The lease times of a round.
pub fn tuning() -> Tuning {
    Tuning { renew: RENEW, poll: POLL, expire: EXPIRE, ..Tuning::default() }
}

/// An `App` of a round: the branch `BRANCH`, the lease times of a round, the
/// shared clock and the boot id `boot` (no machine id, so the liveness judge
/// of another host gives `Unknown`, and it waits the full `expire`). Its
/// store and its journals make no sync call (`FileSync::Skip`): a round
/// stops no system, and on macOS each full sync costs 20-35 ms (#490).
pub fn app(clock: &Arc<ManualClock>, boot: u8, fault: Option<&Arc<HostFault>>) -> App {
    let config = slicefs::Config::builder().branch(BRANCH).build().unwrap();
    let mut b = slicefs::App::builder(config)
        .file_sync(FileSync::Skip)
        .tuning(tuning())
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .host_ids(HostIds::new(None, Some([boot; 16])));
    if let Some(f) = fault {
        b = b.backend(Arc::new(FaultBackend::new(Arc::clone(f))));
    }
    b.build().unwrap()
}

/// A new store in `dir/store`, seeded from an empty folder into the tag
/// `base` through an `App` with no fault on `clock`, and the branch `BRANCH`
/// cloned from that tag: the model before the load is empty.
pub fn seeded(clock: &Arc<ManualClock>, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let store = dir.join("store");
    slicefs_cli::test_flow::create_seed_clone(&app(clock, 0x5e, None), &store, &src, "base", None).unwrap();
    store
}

/// The lines that the lease of host B printed.
#[derive(Clone, Default)]
pub struct Lines(Arc<Mutex<Vec<String>>>);

impl Lines {
    pub fn setup(&self) -> LeaseSetup {
        let list = Arc::clone(&self.0);
        LeaseSetup { print_every: Duration::from_secs(1), sink: Arc::new(move |l| list.lock().unwrap().push(l.to_string())) }
    }

    pub fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    pub fn with(&self, part: &str) -> usize {
        self.all().iter().filter(|l| l.contains(part)).count()
    }
}

pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// Copy the journal folder of host A into the journal folder of host B (the
/// disk of A moved to B). Call it after the halt and before the clock moves.
pub fn copy_journal(app_a: &App, app_b: &App, store: &Path, a_local: &Path, b_local: &Path) {
    let at = Location::Dir(store.to_path_buf());
    copy_dir(&app_a.journal_dir(&at, Some(a_local)), &app_b.journal_dir(&at, Some(b_local)));
}

/// Host A: a branch writer built as `mount::start` builds one, with no ctl.
pub struct HostA {
    pub app: App,
    pub fs: Arc<SliceFsFilesystem>,
    pub fault: Arc<HostFault>,
    commit_stop: Arc<StopSignal>,
    commit_timer: JoinHandle<()>,
    renew: RenewThread,
}

impl HostA {
    /// Open the branch `BRANCH` of `store` with its journal in `a_local`;
    /// start the flusher, the commit timer and the renew thread.
    pub fn start(clock: &Arc<ManualClock>, store: &Path, a_local: &Path, fault: &Arc<HostFault>) -> HostA {
        Self::start_with(clock, store, a_local, fault, COMMIT_INTERVAL)
    }

    /// `start` with the commit interval `commit_interval` of the commit timer.
    pub fn start_with(clock: &Arc<ManualClock>, store: &Path, a_local: &Path, fault: &Arc<HostFault>, commit_interval: Duration) -> HostA {
        Self::start_on(app(clock, 0xa1, Some(fault)), store, a_local, fault, BRANCH, commit_interval)
    }

    /// One root of host A on the `App` `app` (whose backend is the hook of
    /// `fault`): the branch `branch` of `store` with its journal in `a_local`.
    /// Two roots of one host share `app` and `fault`.
    pub fn start_on(app: App, store: &Path, a_local: &Path, fault: &Arc<HostFault>, branch: &str, commit_interval: Duration) -> HostA {
        let (meta, io, _log) = mount::load_store_on(
            &app,
            store,
            mount::parse_wal_config(None),
            None,
            metadata::store_io::NODE_CACHE_BYTES,
            Some(branch),
            Some(a_local),
        )
        .unwrap();
        // The stall limit of the config of `app`, as `mount::start` gives it.
        let fs = SliceFsFilesystem::with_stall_limit(meta, io, Some(store.to_path_buf()), app.stall_limit());
        fs.set_dirty_config(&DirtyConfig::default());
        let fs = Arc::new(fs);
        fs.start_flusher();
        let commit_stop = StopSignal::with_clock(fs.clock());
        let commit_timer = slicefs_cli::commit_timer::spawn_commit_timer(Arc::downgrade(&fs), fs.commit_gate(), commit_interval, Arc::clone(&commit_stop));
        let renew = RenewThread::start(Arc::clone(fs.content()), branch.to_string(), Arc::new(|_: &str| {}));
        HostA { app, fs, fault: Arc::clone(fault), commit_stop, commit_timer, renew }
    }

    /// End host A after the check: stop its threads on a helper, release the
    /// halt, and move the clock until the helper ended. The file system is
    /// dropped on the helper, after its threads. Each store call fails after
    /// the release, so the drop writes nothing to the store of B.
    pub fn teardown(self, clock: &ManualClock) -> bool {
        self.teardown_with(clock, None)
    }

    /// `teardown` that first joins the load thread `load` on the helper: a
    /// load that is halted ends after the release.
    pub fn teardown_with(self, clock: &ManualClock, load: Option<JoinHandle<()>>) -> bool {
        let HostA { app, fs, fault, commit_stop, commit_timer, renew } = self;
        let helper = move || {
            let load_ok = load.is_none_or(|h| h.join().is_ok());
            fs.stop_flusher();
            commit_stop.stop();
            let _ = commit_timer.join();
            renew.stop();
            drop(fs);
            drop(app);
            assert!(load_ok, "the load thread of host A panicked");
        };
        fault.release();
        run_helper(clock, "host-a-stop", helper)
    }
}

/// Host B: the real `mount::start` on its own journal folder.
pub struct HostB {
    pub app: App,
    pub started: Started,
}

impl HostB {
    /// Start host B inside `clock.drive`: its open waits on the clock until
    /// the lease of A expired. It returns host B and the virtual time of the
    /// open.
    pub fn start(clock: &Arc<ManualClock>, store: &Path, b_local: &Path, lines: &Lines) -> (HostB, Duration) {
        let app = app(clock, 0xb2, None);
        let args = StartArgs { local_dir: Some(b_local.to_path_buf()), lease: lines.setup(), ..StartArgs::default() };
        let t0 = clock.now();
        let started = clock.drive(POLL, LIMIT, || mount::start(&app, store, &args, None)).unwrap();
        let used = clock.now() - t0;
        (HostB { app, started }, used)
    }

    /// Start host B on the branch `branch`, as `start`. It also returns the
    /// lines of the start (the `Replayed` line of a replay is one of them).
    pub fn start_root(clock: &Arc<ManualClock>, store: &Path, b_local: &Path, lines: &Lines, branch: &str) -> (HostB, Duration, Vec<String>) {
        let app = app(clock, 0xb2, None);
        let args = StartArgs { branch: Some(branch.to_string()), local_dir: Some(b_local.to_path_buf()), lease: lines.setup(), ..StartArgs::default() };
        let said = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&said);
        let out: slicefs_cli::lease::Sink = Arc::new(move |l: &str| into.lock().unwrap().push(l.to_string()));
        let t0 = clock.now();
        let started = clock.drive(POLL, LIMIT, || mount::start_with_lines(&app, store, &args, None, out)).unwrap();
        let used = clock.now() - t0;
        let said = said.lock().unwrap().clone();
        (HostB { app, started }, used, said)
    }

    /// Stop host B on a helper while the clock moves.
    pub fn teardown(self, clock: &ManualClock) -> bool {
        let HostB { app, started } = self;
        run_helper(clock, "host-b-stop", move || {
            started.stop();
            drop(app);
        })
    }
}

/// Run `f` on a helper thread named `name`, and move the clock by `POLL`
/// each `TEARDOWN_PACE` of real time until the helper ended (at most `LIMIT`
/// of virtual time; the watchdog of the test bounds the real time). It
/// returns true when the helper ended with no panic.
fn run_helper(clock: &ManualClock, name: &str, f: impl FnOnce() + Send + 'static) -> bool {
    let (tx, rx) = mpsc::channel::<()>();
    let h = std::thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            f();
            let _ = tx.send(());
        })
        .unwrap();
    let mut ended = false;
    clock.advance_until(POLL, LIMIT, || {
        // real time: watchdog: the real-time pace of one pass of the advance_until poll; the poll ends when the helper has ended
        ended = ended || !matches!(rx.recv_timeout(TEARDOWN_PACE), Err(mpsc::RecvTimeoutError::Timeout));
        ended
    });
    h.join().is_ok()
}
