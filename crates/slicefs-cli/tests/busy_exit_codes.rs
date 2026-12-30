//! Owner answer Q2 of Phase 71 (#422), end to end: the `slicefs` process
//! exits 75 (`EX_TEMPFAIL`) when `root commit` gives up on a busy store.
//!
//! The test starts a mount in this process (`mount::start_with_lines`, no
//! FUSE) on a `storage_engine::ManualClock`, with `mount.stall_limit` 7 s and
//! a backend that holds the pack writes while the test says so (the
//! directory backend, so the child process reads the header and the control
//! files from the disk). The store rig follows the busy-store rig rule of
//! Plan 71-01: two helper threads hold both upload slots with held pack
//! writes, the open pack is full, and a dirty file keeps the objects of the
//! commit in it, so the pre-gate sync of the commit waits in the slot wait
//! of the flush and never uploads into the held disk.
//!
//! The child process (`slicefs root commit <store>`) is not a clock thread.
//! So the test thread first waits in real time until the request thread of
//! the mount waits on the clock, then moves the clock until the retry of the
//! commit gave up (`busy_limit` of the store), and then waits in real time
//! for the exit of the child: no test waits a real stall limit.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use slicefs::{Backend, DirBackend, FileSync, Location, Parts};
use slicefs_cli::filesystem::SliceFsFilesystem;
use storage::{Listed, PackName, SharedPacks};
use storage_engine::{Clock, ManualClock, Tuning};

/// The stall limit of the mount (`mount.stall_limit`).
const STALL: Duration = Duration::from_secs(7);
/// The step of each move of the clock.
const STEP: Duration = Duration::from_secs(1);
/// The hand-back of the rig threads that put to fill the store: a put that
/// waits for a slot gives the busy result after it.
const RIG_HAND_BACK: Duration = Duration::from_millis(150);
/// The most real time that a held pack write waits: the bound of a test
/// that does not end its hold.
const HOLD_CAP: Duration = Duration::from_secs(60);
/// The real-time bound of a wait for an event of the rig or of the child
/// process (the start of a process and the 200 ms polls of the spool).
const EVENT: Duration = Duration::from_secs(60);

/// The pack writes of the store wait while the test holds the disk.
#[derive(Default)]
struct HeldDisk {
    /// (the writes wait, the writes that wait now).
    state: Mutex<(bool, usize)>,
    changed: Condvar,
    /// The pack writes in flight now: held ones and ones that write.
    inflight: std::sync::atomic::AtomicUsize,
}

impl HeldDisk {
    /// Hold (`true`) or let go the pack writes of all threads.
    fn hold(&self, on: bool) {
        self.state.lock().unwrap().0 = on;
        self.changed.notify_all();
    }

    /// The pack writes that wait now.
    fn parked(&self) -> usize {
        self.state.lock().unwrap().1
    }

    /// True when no pack write runs now that the hold does not hold: the
    /// clock of a test can move with no upload in flight (an upload thread
    /// is not a thread of the clock).
    fn quiet(&self) -> bool {
        let st = self.state.lock().unwrap();
        self.inflight.load(Ordering::SeqCst) == st.1
    }

    /// A pack write: it waits while the disk is held, then `write` runs.
    fn write<T>(&self, write: impl FnOnce() -> T) -> T {
        self.inflight.fetch_add(1, Ordering::SeqCst);
        self.wait_if_held();
        let r = write();
        self.inflight.fetch_sub(1, Ordering::SeqCst);
        r
    }

    /// A pack write waits here while the disk is held.
    fn wait_if_held(&self) {
        let mut st = self.state.lock().unwrap();
        if !st.0 {
            return;
        }
        st.1 += 1;
        // real time: watchdog: a held pack write goes on by itself after HOLD_CAP, so a test that fails does not hang
        let (mut st, _) = self.changed.wait_timeout_while(st, HOLD_CAP, |st| st.0).unwrap();
        st.1 -= 1;
    }
}

/// The directory backend with the hold of [`HeldDisk`] on its pack writes.
struct HeldBackend(Arc<HeldDisk>);

impl Backend for HeldBackend {
    fn scheme(&self) -> &str {
        DirBackend.scheme()
    }

    fn home_key(&self, at: &Location) -> Vec<u8> {
        DirBackend.home_key(at)
    }

    fn connect(&self, at: &Location, home: &Path) -> io::Result<Parts> {
        let inner = DirBackend.connect_with(at, home, FileSync::Skip)?;
        Ok(Parts { packs: Arc::new(HeldPacks { inner: inner.packs, disk: Arc::clone(&self.0) }), values: inner.values, scratch: inner.scratch })
    }
}

struct HeldPacks {
    inner: Arc<dyn SharedPacks>,
    disk: Arc<HeldDisk>,
}

impl SharedPacks for HeldPacks {
    fn max_pack(&self) -> u64 {
        self.inner.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.disk.write(|| self.inner.write(name, data))
    }
    fn write_shared(&self, name: PackName, data: Arc<Vec<u8>>) -> storage::Result<()> {
        self.disk.write(|| self.inner.write_shared(name, data))
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.inner.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.inner.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(Listed) -> storage::Result<()>) -> storage::Result<()> {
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

/// Bytes that do not compress, different for each `seed`.
fn noise(n: usize, seed: u64) -> Vec<u8> {
    let mut x = (seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

/// Yield until `cond` is true; fail the test after `EVENT` with `what` and
/// `detail()`.
fn until(what: &str, detail: impl Fn() -> String, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        // real time: event-wait: the bound of a wait for an event of the rig or of the child process
        assert!(start.elapsed() < EVENT, "no event: {what}: {}", detail());
        std::thread::yield_now();
    }
}

/// The parse of a `Duration` in its `Debug` form ("7s", "7.05s", "150ms",
/// "3µs", "0ns"), as `ManualClock::describe` prints it.
fn debug_duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (num, scale) = if let Some(n) = s.strip_suffix("ns") {
        (n, 1e-9)
    } else if let Some(n) = s.strip_suffix("µs") {
        (n, 1e-6)
    } else if let Some(n) = s.strip_suffix("ms") {
        (n, 1e-3)
    } else {
        (s.strip_suffix('s')?, 1.0)
    };
    num.parse::<f64>().ok().map(|v| Duration::from_secs_f64(v * scale))
}

/// True when the thread `name` waits on `clock` now: a sleep or a slice
/// wait of it whose deadline is after the time of the clock, in one read of
/// `ManualClock::describe`. A slice record whose deadline passed stays
/// until the next slice of the thread, and the thread can run then, so it
/// does not count. A test moves the clock for a thread that is not a clock
/// thread only while this is true (else the clock can run past the thread).
fn waits_on_clock(clock: &ManualClock, name: &str) -> bool {
    let d = clock.describe();
    let Some(now) = d.strip_prefix("clock at ").and_then(|r| r.split(';').next()).and_then(debug_duration) else { return false };
    let key = format!("{name} until ");
    d.match_indices(&key).any(|(i, _)| {
        let rest = &d[i + key.len()..];
        let end = rest.find([';', ']']).unwrap_or(rest.len());
        debug_duration(&rest[..end]).is_some_and(|deadline| deadline > now)
    })
}

/// Two helper threads that put until each one waits in a held pack write,
/// so both upload slots of the store wait. They block on a std condvar, not
/// on the clock.
struct Helpers {
    disk: Arc<HeldDisk>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Helpers {
    fn start(disk: &Arc<HeldDisk>, fs: &Arc<SliceFsFilesystem>) -> Helpers {
        disk.hold(true);
        let stop = Arc::new(AtomicBool::new(false));
        let threads = (0..2u64)
            .map(|h| {
                let (fs, stop) = (Arc::clone(fs), Arc::clone(&stop));
                std::thread::spawn(move || {
                    // A put that finds no free slot gives up quickly.
                    let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
                    let mut n = 0u64;
                    while !stop.load(Ordering::SeqCst) {
                        // An error is a busy store: the loop looks at `stop` and goes on.
                        let _ = fs.content().put(&noise(4 << 10, 1000 * (h + 1) + n));
                        n += 1;
                    }
                })
            })
            .collect();
        until("both upload slots wait in the held disk", || format!("{} parked", disk.parked()), || disk.parked() >= 2);
        Helpers { disk: Arc::clone(disk), stop, threads }
    }

    /// Stop the helpers, end the hold, and wait until the helpers ended.
    fn free(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.disk.hold(false);
        let threads = std::mem::take(&mut self.threads);
        until("the helpers ended", String::new, || threads.iter().all(JoinHandle::is_finished));
        for t in threads {
            t.join().expect("a helper panicked");
        }
    }
}

impl Drop for Helpers {
    fn drop(&mut self) {
        if !self.threads.is_empty() {
            self.free();
        }
    }
}

/// Put small objects until a put meets the busy store (the open pack is
/// full and both upload slots wait): the next put of the commit then needs a
/// slot too.
fn fill_open_pack(fs: &SliceFsFilesystem) {
    let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
    for i in 0u64..64 {
        if let Err(e) = fs.content().put(&noise(4 << 10, 7_000_000 + i)) {
            assert!(chunk_store::is_store_busy(&e), "put {i}: {e}");
            return;
        }
    }
    panic!("the store never met the cap of its upload slots");
}

/// A seeded store in `dir/store` with the `App` of its mount: the manual
/// clock `clock`, the held disk `disk`, packs of four objects and the stall
/// limit `STALL`.
fn rig(dir: &Path, clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>) -> (slicefs::App, PathBuf) {
    let config = slicefs::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    let app = slicefs::App::builder(config)
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .tuning(Tuning { pack_objects: 4, ..Tuning::default() })
        .backend(Arc::new(HeldBackend(Arc::clone(disk))))
        .file_sync(FileSync::Skip)
        .build()
        .unwrap();
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::test_flow::create_seed_clone(&app, &store, &src, "base", None).unwrap();
    (app, store)
}

/// Owner answer Q2: `slicefs root commit <store>` on a mount whose store
/// makes no progress for the stall limit exits 75, and its error line is
/// the text of the server, which names the stall limit. On the plan start
/// (and under mutation M23: the server writes a plain error) it exits 1.
#[test]
fn root_commit_on_a_busy_mount_exits_75() {
    let dir = tempfile::TempDir::new().unwrap();
    let clock = ManualClock::new();
    let disk = Arc::new(HeldDisk::default());
    let (app, store) = rig(dir.path(), &clock, &disk);
    let quiet: slicefs_cli::lease::Sink = Arc::new(|_: &str| {});
    let started = slicefs_cli::mount::start_with_lines(&app, &store, &slicefs_cli::mount::StartArgs::default(), None, quiet).unwrap();
    let fs = Arc::clone(&started.fs);
    let (ino, fh) = fs.test_create(1, "stuck", 0o644, 0, 0, 0).unwrap();
    let data = noise(16 << 10, 84);
    assert_eq!(fs.test_write(fh, 0, &data), Ok(data.len() as u32));
    let mut helpers = Helpers::start(&disk, &fs);
    clock.drive(STEP, slicefs::config::STALL_LIMIT_DEFAULT, || fill_open_pack(&fs));
    let before = fs.busy_counters().snapshot();
    let t0 = clock.now();

    let (out, err) = (dir.path().join("commit.out"), dir.path().join("commit.err"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_slicefs"))
        .args(["root", "commit"])
        .arg(&store)
        .stdin(Stdio::null())
        .stdout(File::create(&out).unwrap())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .expect("run slicefs");
    let stderr = || std::fs::read_to_string(&err).unwrap_or_default();
    // The request thread of the mount (`slicefs-ctl`) runs the commit; it
    // is not a clock thread. Before each step the clock waits (real time)
    // until that thread waits on the clock (the slot wait of its pre-gate
    // sync, or a pause of the retry) or its retry gave up (`busy_limit`).
    let gave_up = || fs.busy_counters().snapshot().busy_limit > before.busy_limit;
    clock.advance_until(STEP, 4 * STALL, || {
        until("the request thread of the mount waits on the clock or gave up", || format!("{}; stderr of the child: {}", clock.describe(), stderr()), || gave_up() || waits_on_clock(&clock, "slicefs-ctl"));
        gave_up()
    });
    let waited = clock.now() - t0;
    let mut status: Option<ExitStatus> = None;
    until("the child process exits", || format!("stderr of the child: {}", stderr()), || {
        status = child.try_wait().unwrap();
        status.is_some()
    });
    let after = fs.busy_counters().snapshot();
    helpers.free();
    let released = fs.test_release(ino, fh);
    let committed = clock.drive(STEP, slicefs::config::STALL_LIMIT_DEFAULT, || fs.shutdown());
    drop(fs);
    started.stop();

    let stderr = stderr();
    let code = status.and_then(|s| s.code());
    eprintln!("root commit on a busy mount: exit {code:?} after {waited:?} of the clock; stderr: {stderr}");
    assert_eq!(code, Some(75), "the process must exit 75 (EX_TEMPFAIL) for a busy give-up; stderr: {stderr}");
    assert!(
        stderr.contains("slicefs root error: commit failed: the store is busy: it made no progress for 7 s"),
        "the error line is the text of the server, which names the stall limit: {stderr}"
    );
    assert!(std::fs::read_to_string(&out).unwrap().is_empty(), "no commit hash on stdout");
    assert!(waited >= STALL, "the request gave up after {waited:?}, before the stall limit {STALL:?}");
    assert_eq!(after.busy_limit, before.busy_limit + 1, "one busy_limit");
    assert!(after.slot_wait > before.slot_wait, "the busy try did not end at a slot wait");
    assert_eq!(released, Ok(()), "the release");
    assert!(committed, "the unmount commits");
}

// ── Review WR-02, WR-03 (Plan 71-15): the exit code of each command that puts ─

/// The `App` of the command tests: the held disk `disk`, the manual clock
/// `clock`, packs of four objects and the stall limit `STALL` (the engine
/// stall of a slot wait and of a flush wait follows it).
fn command_app(clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>) -> slicefs::App {
    let config = slicefs::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    slicefs::App::builder(config)
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .tuning(Tuning { pack_objects: 4, ..Tuning::default() })
        .backend(Arc::new(HeldBackend(Arc::clone(disk))))
        .file_sync(FileSync::Skip)
        .build()
        .unwrap()
}

/// A new store in `dir/store`, made while the disk is free.
fn new_store(app: &slicefs::App, dir: &Path) -> PathBuf {
    let store = dir.join("store");
    let plain = slicefs_cli::store_create::Request { hash: None, profile: None, salt: None, lines: &[] };
    slicefs_cli::store_create::create(app, &store, &plain).expect("store create on a free disk");
    store
}

/// What the store hook of a command test did (see [`busy_front`]).
#[derive(Default)]
struct Front {
    stop: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// `busy.slot_wait` of the store when the hook made the front busy
    /// (`u64::MAX`: not yet).
    armed_at: std::sync::atomic::AtomicU64,
    /// The clock time when the hook made the front busy.
    armed_clock: Mutex<Option<Duration>>,
    /// A clone of the front of the command, from the hook. The drop of the
    /// last clone of a front ends its writer and waits for its uploads (the
    /// held ones too). With this clone that drop is not in the command: the
    /// test drops it after the command returned and the hold ended.
    cs: Mutex<Option<Arc<chunk_store::ChunkStore>>>,
}

/// The store hook of a seed or an import (`SeedHooks::on_store`): it makes
/// the own front of the command busy before the first put of the build, as
/// the rig of `root_commit_on_a_busy_mount_exits_75` does it on a mount.
/// The disk holds the pack writes; two helpers put until both upload slots
/// wait in the held disk (then they stop); the hook thread fills the open
/// pack. So the next put of the command that needs a slot waits in the slot
/// wait until the stall limit, and no upload ends while the disk is held.
fn busy_front(disk: &Arc<HeldDisk>, app: &slicefs::App, front: &Arc<Front>) -> slicefs_cli::seed::StoreHook {
    busy_front_on(disk, app.clock(), front)
}

/// [`busy_front`] with the clock `clock` and no `App`: the hook reads the
/// busy counters of the front (for a store that an `App` opened, the
/// counters of that `App`). For a hook that goes into the `App` (the
/// recovery hook).
fn busy_front_on(disk: &Arc<HeldDisk>, clock: Arc<dyn Clock>, front: &Arc<Front>) -> slicefs_cli::seed::StoreHook {
    let (disk, front) = (Arc::clone(disk), Arc::clone(front));
    front.armed_at.store(u64::MAX, Ordering::SeqCst);
    Arc::new(move |cs: &Arc<chunk_store::ChunkStore>| {
        let busy = cs.busy_counters();
        *front.cs.lock().unwrap() = Some(Arc::clone(cs));
        disk.hold(true);
        for h in 0..2u64 {
            let (cs, stop) = (Arc::clone(cs), Arc::clone(&front.stop));
            let helper = std::thread::Builder::new().name(format!("{RIG_HELPER}{h}"));
            front.threads.lock().unwrap().push(helper.spawn(move || {
                // A put that finds no free slot gives up quickly.
                let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
                let mut n = 0u64;
                while !stop.load(Ordering::SeqCst) {
                    // An error is a busy store: the loop looks at `stop` and goes on.
                    let _ = cs.put(&noise(4 << 10, 9_000_000 * (h + 1) + n));
                    n += 1;
                }
            }).unwrap());
        }
        until("both upload slots wait in the held disk", || format!("{} parked", disk.parked()), || disk.parked() >= 2);
        front.stop.store(true, Ordering::SeqCst);
        let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
        for i in 0u64..64 {
            if let Err(e) = cs.put(&noise(4 << 10, 8_000_000 + i)) {
                assert!(chunk_store::is_store_busy(&e), "put {i}: {e}");
                break;
            }
        }
        *front.armed_clock.lock().unwrap() = Some(clock.now());
        front.armed_at.store(busy.snapshot().slot_wait, Ordering::SeqCst);
    })
}

/// The name of the helper threads of [`busy_front`] (and a number).
const RIG_HELPER: &str = "busy-rig-helper-";

/// The threads of the command that wait on `clock` now: each sleep or slice
/// wait whose deadline is after the time of the clock (see
/// [`waits_on_clock`]), one for each thread. The lease renew thread of the
/// command (`lease-renew`) does not count: it always waits on the clock, so
/// with it the test would move the clock while the command does real work.
/// The helpers of the hook do not count either: they are not the command.
fn command_clock_waiters(clock: &ManualClock) -> usize {
    let d = clock.describe();
    let Some(now) = d.strip_prefix("clock at ").and_then(|r| r.split(';').next()).and_then(debug_duration) else { return 0 };
    let mut names = std::collections::HashSet::new();
    for (i, _) in d.match_indices(" until ") {
        let start = d[..i].rfind(['[', ';']).map_or(0, |s| s + 1);
        let name = d[start..i].trim();
        let rest = &d[i + " until ".len()..];
        let end = rest.find([';', ']']).unwrap_or(rest.len());
        if !name.starts_with("lease-renew") && !name.starts_with(RIG_HELPER) && debug_duration(&rest[..end]).is_some_and(|deadline| deadline > now) {
            names.insert(name.to_owned());
        }
    }
    names.len()
}

/// What a command did on a busy front ([`on_a_busy_front`]).
struct OnBusy {
    /// The exit code that the CLI gives for the error of the command
    /// (`cmd::exit_code`, as `cmd::run` calls it).
    code: i32,
    /// The error text.
    text: String,
    /// The clock time from the arm of the hook to the end of the command.
    took: Duration,
    /// The waits of the command that gave up after the arm of the hook
    /// (`busy.slot_wait`).
    gave_up: u64,
}

/// Run the command `run` (the function that `cmd::run` calls for it) on a
/// thread of its own. The store hook of the command ([`busy_front`]) makes
/// its front busy, and the disk stays held until the command returned: the
/// store makes no progress, so each wait of the command for an upload that
/// starts after the arm gives up at its own stall limit.
///
/// The threads of a seed (the workers) are not threads of the clock. So the
/// test thread moves the clock only while threads of the command wait on it
/// ([`command_clock_waiters`]) and no pack write that the hold does not hold
/// runs (an upload thread is not a thread of the clock: the 71-14 rig race),
/// and each move goes at most to the next deadline: one move never goes on
/// past an event of the command (as the arm of the hook, at the hand-back
/// deadline of its last put). Before the arm one waiter is enough (the
/// hand-back of the hook). From the arm to the first give-up the clock moves
/// only while `waiters` threads of the command wait (the workers of a seed,
/// the one thread of an import): so no first wait of the command starts
/// late, after the clock moved while its thread still did real work. After
/// the first give-up one waiter is enough again: a later wait of the command
/// then meets the stall limit, and the test sees it in `took` and `gave_up`.
fn on_a_busy_front<T: std::fmt::Debug + Send>(clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>, app: &slicefs::App, front: &Arc<Front>, waiters: usize, run: impl FnOnce() -> Result<T, Box<dyn std::error::Error>> + Send) -> OnBusy {
    let busy = app.busy_counters();
    let armed = || front.armed_at.load(Ordering::SeqCst);
    let t0 = clock.now();
    let r = std::thread::scope(|s| {
        // The error as text: a `Box<dyn Error>` is not `Send`.
        let cmd = s.spawn(move || run().map_err(|e| (slicefs_cli::cmd::exit_code(&*e, 1), e.to_string())));
        while !cmd.is_finished() {
            until("threads of the command wait on the clock with no upload in flight, or the command ended", || format!("{}; {} writes in flight, {} held", clock.describe(), disk.inflight.load(Ordering::SeqCst), disk.parked()), || {
                if cmd.is_finished() {
                    return true;
                }
                // The waiters first: a worker waits only after the arm, so
                // when it is in the count the arm below is seen too.
                let now_waiting = command_clock_waiters(clock);
                let at = armed();
                let need = match at != u64::MAX && busy.snapshot().slot_wait == at {
                    true => waiters,
                    false => 1,
                };
                disk.quiet() && now_waiting >= need
            });
            if cmd.is_finished() {
                break;
            }
            let now = clock.now();
            assert!(now - t0 < 10 * STALL, "the command did not end by {:?} of the clock: {}", 10 * STALL, clock.describe());
            clock.advance(clock.next_deadline().map_or(STEP, |d| (d - now).min(STEP)));
        }
        cmd.join().expect("the command panicked")
    });
    let at = front.armed_clock.lock().unwrap().unwrap_or_else(|| panic!("the hook did not make the front busy; the command gave {r:?}"));
    let took = clock.now() - at;
    let gave_up = busy.snapshot().slot_wait - armed();
    disk.hold(false);
    let threads = std::mem::take(&mut *front.threads.lock().unwrap());
    until("the helpers ended", String::new, || threads.iter().all(JoinHandle::is_finished));
    // The last clone of the front: its writer ends here, with the disk free.
    drop(front.cs.lock().unwrap().take());
    match r {
        Ok(v) => panic!("the command did not fail on a busy store after {took:?}: {v:?}"),
        Err((code, text)) => OnBusy { code, text, took, gave_up },
    }
}

/// A folder `dir/src` with `n` files of 16 KiB that do not compress.
fn files_in(dir: &Path, n: usize) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..n {
        std::fs::write(src.join(format!("f{i:03}")), noise(16 << 10, 500 + i as u64)).unwrap();
    }
    src
}

/// The give-up of a command on a busy front (Plan 71-17): it gave up once,
/// at the stall limit, `took` of the clock after the arm of the hook. The
/// first waits of the command start at the arm (the clock does not move
/// before they all wait, see [`on_a_busy_front`]) and the store makes no
/// progress from the arm to the end of the command. So `took` is the stall
/// limit: a second wait for an upload would add a whole one, and a first
/// wait that started late would add the time it was late. Only the first
/// waits of the command (`waiters`) gave up (`busy.slot_wait`, a check with
/// no clock).
fn gave_up_once(what: &str, got: &OnBusy, waiters: usize) {
    let OnBusy { code, text, took, gave_up } = got;
    eprintln!("{what} on a busy store: exit {code} after {took:?}, {gave_up} waits gave up: {text}");
    assert_eq!(*code, 75, "{what} on a store with no progress: {text}");
    assert_eq!(*took, STALL, "{what} gave up after {took:?}, not at the stall limit {STALL:?}");
    assert_eq!(*gave_up, waiters as u64, "{what}: a later wait of the command gave up too ({gave_up} give-ups, {waiters} first waits)");
}

/// The workers of the seed of [`seed_on_a_busy_store_exits_75`].
const SEED_JOBS: usize = 4;

/// Owner answer Q2 (review WR-03): `slicefs seed` of 16 files of 16 KiB
/// into a store whose front is busy (both upload slots wait, no upload
/// ends). The seed must end at the stall limit with exit 75, not 1. Plan
/// 71-17: it gives up once. Before, a worker took the next file after its
/// busy error and waited a new stall limit, and the close flushed the failed
/// build and waited one more (three stall limits in all).
#[test]
fn seed_on_a_busy_store_exits_75() {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let app = command_app(&clock, &disk);
    let store = new_store(&app, dir.path());
    let src = files_in(dir.path(), 16);
    let front = Arc::new(Front::default());
    let hooks = slicefs_cli::seed::SeedHooks { on_store: Some(busy_front(&disk, &app, &front)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::seed::SeedOptions { name: "base".into(), jobs: Some(SEED_JOBS), hooks, ..slicefs_cli::seed::SeedOptions::default() };
    let got = on_a_busy_front(&clock, &disk, &app, &front, SEED_JOBS, || slicefs_cli::seed::run_seed_opts(&app, &store, &src, &opts));
    gave_up_once("the seed", &got, SEED_JOBS);
}

/// The tar of `files` (name, bytes), by the canonical writer. A name that
/// ends with `/` is a directory.
fn tar_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    use slicefs_cli::tar::canon::{EntryKind, TarEntry, TarWriter};
    let mut w = TarWriter::new(Vec::new());
    for (name, data) in files {
        // A name that ends with `/` is a directory member.
        let kind = if name.ends_with('/') { EntryKind::Dir } else { EntryKind::File { size: data.len() as u64 } };
        let entry = TarEntry { path: name.clone().into_bytes(), kind, mode: 0o644, uid: 0, gid: 0, mtime: 1_700_000_000 };
        let mut d: &[u8] = data;
        let src: Option<&mut dyn std::io::Read> = (!data.is_empty()).then_some(&mut d);
        w.entry(&entry, src).unwrap();
    }
    w.finish().unwrap()
}

/// What `slicefs import` of `files` (with `--tar-view` when `tar_view`) did
/// on a new store whose front is busy. The import puts on one thread.
fn import_on_a_busy_store(files: &[(String, Vec<u8>)], tar_view: bool) -> OnBusy {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let app = command_app(&clock, &disk);
    let store = new_store(&app, dir.path());
    let tar = tar_of(files);
    let front = Arc::new(Front::default());
    let hooks = slicefs_cli::seed::SeedHooks { on_store: Some(busy_front(&disk, &app, &front)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::import::ImportOptions { name: "base".into(), tar_view, hooks, ..slicefs_cli::import::ImportOptions::default() };
    on_a_busy_front(&clock, &disk, &app, &front, 1, || slicefs_cli::import::run_import(&app, &store, &tar[..], &opts))
}

/// Owner answer Q2 (review WR-03): `slicefs import` of a tar of 16 files of
/// 16 KiB, with and with no `--tar-view`, into a store whose front is busy.
/// The import must end at the stall limit with exit 75 in both cases. Plan
/// 71-17: it gives up once. Before, the close flushed the failed build and
/// waited a second stall limit.
#[test]
fn import_on_a_busy_store_exits_75() {
    let files: Vec<(String, Vec<u8>)> = (0..16).map(|i| (format!("f{i:03}"), noise(16 << 10, 600 + i))).collect();
    for tar_view in [false, true] {
        gave_up_once(&format!("the import (tar view {tar_view})"), &import_on_a_busy_store(&files, tar_view), 1);
    }
}

/// Review WR-02: `slicefs import --tar-view` of a tar with one directory.
/// The scan puts nothing (a directory has no data, and the literal bytes of
/// the view stay in its writer), so the first put of the import is in the
/// finish of the tar view (`import.rs`, `sink.finish()`). On a busy store that finish
/// gives up at the stall limit, and the import must exit 75. Before, the
/// finish error became text and the import exited 1.
#[test]
fn import_whose_tar_view_finish_meets_a_busy_store_exits_75() {
    let got = import_on_a_busy_store(&[("d/".to_owned(), Vec::new())], true);
    assert!(got.text.starts_with("import: the tar view: "), "the busy put is not the one of the tar view finish: {}", got.text);
    gave_up_once("the import --tar-view of one directory", &got, 1);
}

// ── Plan 71-18: after a give-up, a later wait of the command ends at once ────

/// The `App` of [`command_app`] with a recovery hook that makes the own
/// front of a recovery busy before its replay ([`busy_front_on`]), once.
fn recovery_app(clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>, front: &Arc<Front>) -> slicefs::App {
    hooked_app(clock, disk, front, slicefs::RecoveryPoint::BeforeReplay)
}

/// The `App` of [`command_app`] with a test hook that makes the front of
/// the point `at` busy ([`busy_front_on`]), once.
fn hooked_app(clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>, front: &Arc<Front>, at: slicefs::RecoveryPoint) -> slicefs::App {
    let arm = busy_front_on(disk, Arc::clone(clock) as Arc<dyn Clock>, front);
    let armed = Arc::new(AtomicBool::new(false));
    let hook: slicefs::RecoveryHook = Arc::new(move |p, cs| {
        if p == at && !armed.swap(true, Ordering::SeqCst) {
            arm(cs);
        }
    });
    let config = slicefs::Config::builder().mount_stall_limit(STALL.as_secs()).build().unwrap();
    slicefs::App::builder(config)
        .clock(Arc::clone(clock) as Arc<dyn Clock>)
        .tuning(Tuning { pack_objects: 4, ..Tuning::default() })
        .backend(Arc::new(HeldBackend(Arc::clone(disk))))
        .file_sync(FileSync::Skip)
        .recovery_hook(hook)
        .build()
        .unwrap()
}

/// A seeded store in `dir/store`, made while the disk is free.
fn seeded_store(app: &slicefs::App, dir: &Path) -> PathBuf {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("seed.txt"), b"seed").unwrap();
    let store = dir.join("store");
    slicefs_cli::test_flow::create_seed_clone(app, &store, &src, "base", None).unwrap();
    store
}

/// A mount of `store` with `args` that writes the file `logged.bin` (64 KiB
/// that do not compress) and then crashes: its write log is synced and the
/// mount stops with no shutdown, so the write is only in the write log of
/// the branch. The disk is free.
fn crash_with_a_logged_write(app: &slicefs::App, store: &Path, args: &slicefs_cli::mount::StartArgs) {
    let quiet: slicefs_cli::lease::Sink = Arc::new(|_: &str| {});
    let started = slicefs_cli::mount::start_with_lines(app, store, args, None, quiet).unwrap();
    use slicefs_cli::handlers;
    let fs = &started.fs;
    let handlers::CreateResult::Ok(ino, fh, _) = handlers::handle_create(fs, 1, "logged.bin", 0o100_644, 0o022, 501, 20, libc::O_RDWR) else {
        panic!("create logged.bin")
    };
    let data = noise(64 << 10, 71_18);
    assert!(matches!(handlers::handle_write(fs, fh, 0, &data), handlers::WriteResult::Ok(_)), "write logged.bin");
    assert!(matches!(handlers::handle_release(fs, ino, fh), handlers::EmptyResult::Ok), "release logged.bin");
    fs.meta().flush_wal().unwrap();
    drop(started.stop());
}

/// The give-up of a command on a busy front with no later wait (Plan
/// 71-18): exit 75, `took` the stall limit from the arm of the hook. A
/// later wait of the command ends at once, so it adds no time; it can add
/// to `busy.slot_wait`, so only one give-up or more is checked.
fn gave_up_at_the_stall_limit(what: &str, got: &OnBusy) {
    let OnBusy { code, text, took, gave_up } = got;
    eprintln!("{what} on a busy store: exit {code} after {took:?}, {gave_up} waits gave up: {text}");
    assert_eq!(*code, 75, "{what} on a store with no progress: {text}");
    assert!(*gave_up >= 1, "{what}: no wait of the command gave up ({gave_up}): the front was not busy for it");
    assert_eq!(*took, STALL, "{what} gave up after {took:?}, not at the stall limit {STALL:?}");
}

/// Plan 71-18: `slicefs root commit <store>` with no mount replays the write
/// log of a crash first (`recover_pending_log`). On a store with no progress
/// the replay gives up at the stall limit, and the close of the front after
/// it ends at once: the command exits 75 after one stall limit. Before, the
/// close flushed the open pack and waited a second stall limit (14 s).
#[test]
fn offline_root_commit_whose_replay_meets_a_busy_store_gives_up_at_one_stall_limit() {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let front = Arc::new(Front::default());
    let app = recovery_app(&clock, &disk, &front);
    let store = seeded_store(&app, dir.path());
    crash_with_a_logged_write(&app, &store, &slicefs_cli::mount::StartArgs::default());
    let got = on_a_busy_front(&clock, &disk, &app, &front, 1, || slicefs_cli::roots::commit(&app, &store, None, None, false, None, false));
    assert!(got.text.contains("write log replay failed"), "the busy wait is not the one of the replay: {}", got.text);
    gave_up_at_the_stall_limit("the offline root commit", &got);
}

/// Plan 71-18: `slicefs root keep` of a temporary branch with a write log
/// (a crash of the temp mount) replays that log first. On a store with no
/// progress it gives up at one stall limit, with exit 75. Before, the close
/// after the failed replay waited a second stall limit.
#[test]
fn root_keep_whose_replay_meets_a_busy_store_gives_up_at_one_stall_limit() {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let front = Arc::new(Front::default());
    let app = recovery_app(&clock, &disk, &front);
    let store = seeded_store(&app, dir.path());
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
    let host = refs.resolve(&slicefs::HostPlaces::branch(&app).unwrap(), |_| true).unwrap().commit_key().to_hex();
    let temp = slicefs_cli::mount::StartArgs { commit: Some(host), temp: true, ..slicefs_cli::mount::StartArgs::default() };
    crash_with_a_logged_write(&app, &store, &temp);
    let refs = slicefs_cli::open::ref_map(&app, &store).unwrap();
    let temps = refs.list(&[metadata::names::RefKind::Temp]).unwrap();
    assert_eq!(temps.len(), 1, "the crash keeps the temp branch");
    let id = temps[0].id.to_string();
    let got = on_a_busy_front(&clock, &disk, &app, &front, 1, || slicefs_cli::roots::keep(&app, &store, &id, Some("saved"), false));
    assert!(got.text.contains("did not replay"), "the busy wait is not the one of the replay: {}", got.text);
    gave_up_at_the_stall_limit("the root keep", &got);
}

/// Plan 71-18: `slicefs rehash` into a copy whose front is busy (both
/// upload slots wait, no upload ends; the test hook of the `App` at
/// `RecoveryPoint::CopyOpened`) gives up at one stall limit, with exit 75.
/// It was green on the plan base too: a guard.
#[test]
fn rehash_into_a_busy_copy_gives_up_at_one_stall_limit() {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let front = Arc::new(Front::default());
    let app = hooked_app(&clock, &disk, &front, slicefs::RecoveryPoint::CopyOpened);
    let store = new_store(&app, dir.path());
    let src = files_in(dir.path(), 16);
    let opts = slicefs_cli::seed::SeedOptions { name: "base".into(), ..slicefs_cli::seed::SeedOptions::default() };
    slicefs_cli::seed::run_seed_opts(&app, &store, &src, &opts).expect("the seed on a free disk");
    let dst = dir.path().join("copy");
    let got = on_a_busy_front(&clock, &disk, &app, &front, 1, || {
        let args = slicefs_cli::rehash::RehashArgs::new(&store, Some(&dst), Some("sha256"), false);
        slicefs_cli::rehash::rehash_report_with(&app, &args, &mut |_: &str| {})
    });
    gave_up_at_the_stall_limit("the rehash", &got);
}
