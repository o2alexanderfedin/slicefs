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
}

/// The store hook of a seed or an import (`SeedHooks::on_store`): it makes
/// the own front of the command busy before the first put of the build, as
/// the rig of `root_commit_on_a_busy_mount_exits_75` does it on a mount.
/// The disk holds the pack writes; two helpers put until both upload slots
/// wait in the held disk (then they stop); the hook thread fills the open
/// pack. So the next put of the command that needs a slot waits in the slot
/// wait until the stall limit, and no upload ends.
fn busy_front(disk: &Arc<HeldDisk>, app: &slicefs::App, front: &Arc<Front>) -> slicefs_cli::seed::StoreHook {
    let (disk, busy, front, clock) = (Arc::clone(disk), app.busy_counters(), Arc::clone(front), app.clock());
    front.armed_at.store(u64::MAX, Ordering::SeqCst);
    Arc::new(move |cs: &Arc<chunk_store::ChunkStore>| {
        disk.hold(true);
        for h in 0..2u64 {
            let (cs, stop) = (Arc::clone(cs), Arc::clone(&front.stop));
            front.threads.lock().unwrap().push(std::thread::spawn(move || {
                // A put that finds no free slot gives up quickly.
                let _hand_back = storage_engine::HandBack::enter(Some(RIG_HAND_BACK));
                let mut n = 0u64;
                while !stop.load(Ordering::SeqCst) {
                    // An error is a busy store: the loop looks at `stop` and goes on.
                    let _ = cs.put(&noise(4 << 10, 9_000_000 * (h + 1) + n));
                    n += 1;
                }
            }));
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

/// True when a thread of the command waits on `clock` now: a sleep or a
/// slice wait whose deadline is after the time of the clock (see
/// [`waits_on_clock`]). The lease renew thread of the command
/// (`lease-renew`) does not count: it always waits on the clock, so with it
/// the test would move the clock while the command does real work.
fn command_waits_on_clock(clock: &ManualClock) -> bool {
    let d = clock.describe();
    let Some(now) = d.strip_prefix("clock at ").and_then(|r| r.split(';').next()).and_then(debug_duration) else { return false };
    d.match_indices(" until ").any(|(i, _)| {
        let start = d[..i].rfind(['[', ';']).map_or(0, |s| s + 1);
        let name = d[start..i].trim();
        let rest = &d[i + " until ".len()..];
        let end = rest.find([';', ']']).unwrap_or(rest.len());
        !name.starts_with("lease-renew") && debug_duration(&rest[..end]).is_some_and(|deadline| deadline > now)
    })
}

/// Run the command `run` (the function that `cmd::run` calls for it) on a
/// thread of its own. A seed spreads its work over worker threads that are
/// not threads of the clock, so the test thread moves the clock one step at
/// a time, each time only when a thread of the command waits on the clock
/// ([`command_waits_on_clock`]: the hand-back of the hook, a slot wait). The store hook
/// of the command ([`busy_front`]) makes its front busy. The test thread
/// ends the hold of the disk as soon as a put of the command has given up
/// at a slot wait (`busy.slot_wait` grew after the hook), before it moves
/// the clock again: the command then ends with the error of that put, and
/// the uploads of the helpers end. The exit code
/// that the CLI gives for the error (`cmd::exit_code`, as `cmd::run` calls
/// it), the error text, and the clock time from the arm of the hook to the
/// end of the command (before the arm, the waits of the helpers move the
/// clock too).
fn on_a_busy_front<T: std::fmt::Debug + Send>(clock: &Arc<ManualClock>, disk: &Arc<HeldDisk>, app: &slicefs::App, front: &Arc<Front>, run: impl FnOnce() -> Result<T, Box<dyn std::error::Error>> + Send) -> (i32, String, Duration) {
    let busy = app.busy_counters();
    let gave_up = || {
        let armed = front.armed_at.load(Ordering::SeqCst);
        armed != u64::MAX && busy.snapshot().slot_wait > armed
    };
    let t0 = clock.now();
    let r = std::thread::scope(|s| {
        // The error as text: a `Box<dyn Error>` is not `Send`.
        let cmd = s.spawn(move || run().map_err(|e| (slicefs_cli::cmd::exit_code(&*e, 1), e.to_string())));
        let mut freed = false;
        while !cmd.is_finished() {
            // The clock moves only when a thread of the command waits on it
            // and no pack write that the hold does not hold runs (an upload
            // thread is not a thread of the clock: the 71-14 rig race).
            until("a thread of the command waits on the clock with no upload in flight, a put gave up, or the command ended", || format!("{}; {} writes in flight, {} held", clock.describe(), disk.inflight.load(Ordering::SeqCst), disk.parked()), || cmd.is_finished() || (!freed && gave_up()) || (disk.quiet() && command_waits_on_clock(clock)));
            // A put gave up: free the disk before the clock moves again,
            // and wait until the held writes ended (real time), so no
            // later wait of the command meets a second stall.
            if !freed && gave_up() {
                disk.hold(false);
                until("the held pack writes ended", || format!("{} parked", disk.parked()), || disk.parked() == 0);
                freed = true;
                continue;
            }
            if cmd.is_finished() {
                break;
            }
            assert!(clock.now() - t0 < 10 * STALL, "the command did not end by {:?} of the clock: {}", 10 * STALL, clock.describe());
            clock.advance(STEP);
        }
        cmd.join().expect("the command panicked")
    });
    let armed = front.armed_clock.lock().unwrap().expect("the hook made the front busy");
    let took = clock.now() - armed;
    disk.hold(false);
    let threads = std::mem::take(&mut *front.threads.lock().unwrap());
    until("the helpers ended", String::new, || threads.iter().all(JoinHandle::is_finished));
    match r {
        Ok(v) => panic!("the command did not fail on a busy store after {took:?}: {v:?}"),
        Err((code, text)) => (code, text, took),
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

/// Owner answer Q2 (review WR-03): `slicefs seed` of 16 files of 16 KiB
/// into a store whose front is busy (both upload slots wait, no upload
/// ends). The seed must end at the stall limit with exit 75, not 1.
#[test]
fn seed_on_a_busy_store_exits_75() {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let app = command_app(&clock, &disk);
    let store = new_store(&app, dir.path());
    let src = files_in(dir.path(), 16);
    let front = Arc::new(Front::default());
    let hooks = slicefs_cli::seed::SeedHooks { on_store: Some(busy_front(&disk, &app, &front)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::seed::SeedOptions { name: "base".into(), hooks, ..slicefs_cli::seed::SeedOptions::default() };
    let (code, text, took) = on_a_busy_front(&clock, &disk, &app, &front, || slicefs_cli::seed::run_seed_opts(&app, &store, &src, &opts));
    eprintln!("seed on a busy store: exit {code} after {took:?}: {text}");
    assert_eq!(code, 75, "seed on a store with no progress: {text}");
    assert!(took >= STALL && took <= 2 * STALL, "the seed gave up after {took:?}, not at the stall limit {STALL:?}");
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

/// The exit code, the text and the clock time of `slicefs import` of
/// `files` (with `--tar-view` when `tar_view`) into a new store whose front
/// is busy.
fn import_on_a_busy_store(files: &[(String, Vec<u8>)], tar_view: bool) -> (i32, String, Duration) {
    let dir = tempfile::TempDir::new().unwrap();
    let (clock, disk) = (ManualClock::new(), Arc::new(HeldDisk::default()));
    let app = command_app(&clock, &disk);
    let store = new_store(&app, dir.path());
    let tar = tar_of(files);
    let front = Arc::new(Front::default());
    let hooks = slicefs_cli::seed::SeedHooks { on_store: Some(busy_front(&disk, &app, &front)), ..slicefs_cli::seed::SeedHooks::default() };
    let opts = slicefs_cli::import::ImportOptions { name: "base".into(), tar_view, hooks, ..slicefs_cli::import::ImportOptions::default() };
    on_a_busy_front(&clock, &disk, &app, &front, || slicefs_cli::import::run_import(&app, &store, &tar[..], &opts))
}

/// Owner answer Q2 (review WR-03): `slicefs import` of a tar of 16 files of
/// 16 KiB, with and with no `--tar-view`, into a store whose front is busy.
/// The import must end at the stall limit with exit 75 in both cases.
#[test]
fn import_on_a_busy_store_exits_75() {
    let files: Vec<(String, Vec<u8>)> = (0..16).map(|i| (format!("f{i:03}"), noise(16 << 10, 600 + i))).collect();
    for tar_view in [false, true] {
        let (code, text, took) = import_on_a_busy_store(&files, tar_view);
        eprintln!("import (tar view {tar_view}) on a busy store: exit {code} after {took:?}: {text}");
        assert_eq!(code, 75, "import (tar view {tar_view}) on a store with no progress: {text}");
        assert!(took >= STALL && took <= 2 * STALL, "the import (tar view {tar_view}) gave up after {took:?}, before the stall limit {STALL:?}");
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
    let (code, text, took) = import_on_a_busy_store(&[("d/".to_owned(), Vec::new())], true);
    eprintln!("import --tar-view of one directory on a busy store: exit {code} after {took:?}: {text}");
    assert!(text.starts_with("import: the tar view: "), "the busy put is not the one of the tar view finish: {text}");
    assert_eq!(code, 75, "the busy finish of the tar view lost its type: {text}");
    assert!(took >= STALL && took <= 2 * STALL, "the import gave up after {took:?}, before the stall limit {STALL:?}");
}
