//! The criterion tests of Phase 70 (#734): a put that waits for a free upload
//! slot. A test with an ignore text was red on the phase base (`030a3894`)
//! for the reason of the old rule; the plan that its ignore text names makes
//! it green. A test with no ignore text is a guard: it passes on the base,
//! and a later plan proves it with a mutation.
//!
//! The rig: two writers on one `Store` (one shared `Store::progress`). The
//! upload slots of writer A are held in a test backend (`Turnstile`), and a
//! put P of writer A waits for a slot. Writer B ends an upload when the test
//! says so. Each test runs on a `ManualClock`; real time only bounds the
//! events of other threads.

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{JoinHandle, ThreadId};
use std::time::{Duration, Instant};
use storage::mem_shared::MemShared;
use storage::{ErrorKind, PackName, SharedPacks, Space, StoreError, Values};
use storage_engine::{BusySnapshot, Clock, Error, HandBack, InScope, ManualClock, ObjectId, Put, SlotReservation, SlotWait, Store, Tuning, Writer};

/// The default stall limit of the slot wait (`mount.stall_limit`, 60 s).
const LIMIT: Duration = Duration::from_secs(60);
/// The time between two upload ends of writer B: just below the stall limit.
const ROUND: Duration = Duration::from_secs(59);
/// The upload ends of writer B in a test with progress (590 s in all).
const ROUNDS: u32 = 10;
/// One step of the clock in a test of the exact stall limit.
const STEP: Duration = Duration::from_secs(1);
/// The real-time bound of a result of another thread.
const EVENT: Duration = Duration::from_secs(20);
/// The real time after which the watchdog of a test aborts the process.
const DOG: Duration = Duration::from_secs(180);
/// The size of an object of the case-1 rig (a pack of one object).
const OBJECT: usize = 1500;
/// The size of a large object of the case-2 rig (a large pack of its own).
const LARGE: usize = 9000;

/// Bytes that do not compress.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// Waits (real time, at most 5 s) until `cond` is true; else the test fails
/// with `what`.
fn until(what: &dyn Fn() -> String, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < end, "{}", what());
        // real time: event poll: the held-writes count of the test backend, or a slot wait on the clock
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A call that waits for a held upload does
/// not return until the test lets the upload go, so the watchdog turns a hang
/// into a failure.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: watchdog: a hang guard, not a check of how long a call takes
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// A store clock for a test: it passes each call to a `ManualClock`, and keeps
/// each time that each thread read.
struct Spy {
    clock: Arc<ManualClock>,
    reads: Mutex<std::collections::HashMap<ThreadId, Vec<Duration>>>,
    /// The slices of each thread so far.
    sliced: Mutex<std::collections::HashMap<ThreadId, usize>>,
    /// When on, `slice` records the wait on the `ManualClock` and then gives
    /// `left` itself, as `SystemClock` does: one condvar wait blocks for the
    /// whole time that is left, unless a notify wakes it.
    whole: bool,
    /// See [`Spy::bump_at`].
    bump: Mutex<Option<(ThreadId, Duration, Arc<AtomicU64>)>>,
}

impl Spy {
    fn new(clock: Arc<ManualClock>, whole: bool) -> Arc<Spy> {
        Arc::new(Spy { clock, reads: Default::default(), sliced: Default::default(), whole, bump: Mutex::new(None) })
    }

    /// The first time at or after `t` that `id` read, if there is one.
    fn first_read_from(&self, id: ThreadId, t: Duration) -> Option<Duration> {
        self.reads.lock().unwrap().get(&id)?.iter().copied().find(|r| *r >= t)
    }

    /// The number of clock reads of `id` so far.
    fn reads_of(&self, id: ThreadId) -> usize {
        self.reads.lock().unwrap().get(&id).map_or(0, Vec::len)
    }

    /// True when `id` has waited in slices.
    fn has_sliced(&self, id: ThreadId) -> bool {
        self.slices_of(id) > 0
    }

    /// The slices of `id` so far.
    fn slices_of(&self, id: ThreadId) -> usize {
        self.sliced.lock().unwrap().get(&id).copied().unwrap_or(0)
    }

    /// Arms the clock for the thread `id` and the time `at`: the first
    /// `now()` of that thread at or after that time adds 1 to `progress`
    /// before it reads the time (an upload of the store that ends between
    /// the read of the count and the read of the clock of that turn, #853).
    /// A read of that thread before that time does not use it up.
    fn bump_at(&self, id: ThreadId, at: Duration, progress: Arc<AtomicU64>) {
        *self.bump.lock().unwrap() = Some((id, at, progress));
    }

    /// True when the armed change of the count came (see `bump_at`).
    fn bumped(&self) -> bool {
        self.bump.lock().unwrap().is_none()
    }
}

impl Clock for Spy {
    fn now(&self) -> Duration {
        let mut bump = self.bump.lock().unwrap();
        if let Some((id, at, progress)) = &*bump
            && *id == std::thread::current().id()
            && self.clock.now() >= *at
        {
            progress.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            *bump = None;
        }
        drop(bump);
        let t = self.clock.now();
        self.reads.lock().unwrap().entry(std::thread::current().id()).or_default().push(t);
        t
    }

    fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    fn slice(&self, left: Duration, s: InScope) -> Duration {
        let got = self.clock.slice(left, s);
        // Mark only after the clock has the record of the wait: a test that
        // sees the mark moves the clock at once.
        *self.sliced.lock().unwrap().entry(std::thread::current().id()).or_default() += 1;
        if self.whole { left } else { got }
    }

    fn wait_ends(&self, s: InScope) {
        self.clock.wait_ends(s);
    }

    fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
        self.clock.track(name)
    }
}

/// The state of a [`Turnstile`].
#[derive(Default)]
struct Gate {
    /// The pack writes still to hold: each write that arrives takes one.
    arm: usize,
    /// The writes that are held now.
    held: usize,
    /// Held writes that may go on (see `release_one`).
    go: usize,
    /// Held writes that may fail (see `fail_one`).
    fail: usize,
    /// The held writes that have ended (ok or with an error).
    ended: u64,
    /// When set, no write is held: each held write goes on.
    open: bool,
    /// When set, the next write on an upload thread of a writer
    /// (`slicefs-upload`) panics (see `panic_next_upload`).
    panic_upload: bool,
    /// The next snapshot write (`snap_write`, for example the pack list of
    /// a commit) is held (see `hold_next_snap`).
    snap_arm: bool,
    /// A snapshot write is held now.
    snap_held: bool,
    /// The held snapshot write may go on (see `release_snap`).
    snap_go: bool,
}

/// A backend that holds the next `n` pack writes after `hold_next(n)`, on any
/// thread (an upload thread or the thread of a put), and passes every other
/// write at once. Its waits are std condvar events, never the clock.
struct Turnstile {
    m: Arc<MemShared>,
    st: Mutex<Gate>,
    cv: Condvar,
}

impl Turnstile {
    fn new(m: &Arc<MemShared>) -> Arc<Turnstile> {
        Arc::new(Turnstile { m: m.clone(), st: Mutex::new(Gate::default()), cv: Condvar::new() })
    }

    fn lock(&self) -> MutexGuard<'_, Gate> {
        self.st.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Holds the next `n` pack writes that arrive.
    fn hold_next(&self, n: usize) {
        self.lock().arm += n;
    }

    /// The writes that are held now.
    fn held(&self) -> usize {
        self.lock().held
    }

    /// Waits until `n` writes are held.
    fn wait_held(&self, n: usize) {
        until(&|| format!("held writes: {}, wanted {n}", self.held()), || self.held() == n);
    }

    /// Exactly one held write goes on; this returns when that write has
    /// ended.
    fn release_one(&self) {
        self.let_one(false);
    }

    /// Exactly one held write fails with an error that is not unclear
    /// (`NoSpace`), so the engine does not try it again on the clock; it
    /// stores nothing. This returns when that write has ended.
    fn fail_one(&self) {
        self.let_one(true);
    }

    fn let_one(&self, fail: bool) {
        let mut g = self.lock();
        assert!(g.held > 0, "no write is held");
        let target = g.ended + 1;
        match fail {
            true => g.fail += 1,
            false => g.go += 1,
        }
        self.cv.notify_all();
        while g.ended < target {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Ends the hold: each held write goes on, and no later write is held.
    fn open(&self) {
        let mut g = self.lock();
        g.open = true;
        g.arm = 0;
        drop(g);
        self.cv.notify_all();
    }

    /// The next pack write on an upload thread of a writer panics, as a
    /// backend client that panics.
    fn panic_next_upload(&self) {
        self.lock().panic_upload = true;
    }

    /// Holds the next snapshot write that arrives.
    fn hold_next_snap(&self) {
        self.lock().snap_arm = true;
    }

    /// Waits until a snapshot write is held.
    fn wait_snap_held(&self) {
        until(&|| "no snapshot write is held".to_string(), || self.lock().snap_held);
    }

    /// The held snapshot write goes on.
    fn release_snap(&self) {
        self.lock().snap_go = true;
        self.cv.notify_all();
    }
}

impl SharedPacks for Turnstile {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        let mut g = self.lock();
        if g.panic_upload && std::thread::current().name() == Some("slicefs-upload") {
            g.panic_upload = false;
            drop(g);
            panic!("the turnstile panics this upload");
        }
        if g.open || g.arm == 0 {
            drop(g);
            return self.m.write(name, data);
        }
        g.arm -= 1;
        g.held += 1;
        self.cv.notify_all();
        let fail = loop {
            if g.open {
                break false;
            }
            if g.fail > 0 {
                g.fail -= 1;
                break true;
            }
            if g.go > 0 {
                g.go -= 1;
                break false;
            }
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        };
        g.held -= 1;
        drop(g);
        let r = match fail {
            true => Err(StoreError::with(ErrorKind::NoSpace, "write", "the turnstile fails this write")),
            false => self.m.write(name, data),
        };
        self.lock().ended += 1;
        self.cv.notify_all();
        r
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        SharedPacks::remove(&*self.m, names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
        let mut g = self.lock();
        if g.snap_arm && !g.open {
            g.snap_arm = false;
            g.snap_held = true;
            self.cv.notify_all();
            while !g.snap_go && !g.open {
                g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
            }
            g.snap_held = false;
            g.snap_go = false;
        }
        drop(g);
        self.m.snap_write(name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.snap_read(name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        self.m.snap_each(f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        self.m.snap_remove(names)
    }
}

/// The values of the store (`MemShared`), with a seam to forge the record of
/// a branch. It keeps the last record that a swap wrote in `Space::Branch`.
/// When armed with a record, the next swap in `Space::Branch` writes that
/// record (not the new one) and gives an `Io` error: the writer does not
/// know the result of its swap, and it reads the record again at its next
/// call (`Held::unsure`).
struct Forge {
    m: Arc<MemShared>,
    last: Mutex<Option<Vec<u8>>>,
    armed: Mutex<Option<Vec<u8>>>,
}

impl Forge {
    fn new(m: &Arc<MemShared>) -> Arc<Forge> {
        Arc::new(Forge { m: m.clone(), last: Mutex::default(), armed: Mutex::default() })
    }

    /// The last record that a swap wrote in `Space::Branch`.
    fn last_branch_record(&self) -> Vec<u8> {
        self.last.lock().unwrap().clone().expect("no branch record was written")
    }

    /// The next swap in `Space::Branch` writes `record` and gives an error.
    fn arm(&self, record: Vec<u8>) {
        *self.armed.lock().unwrap() = Some(record);
    }
}

impl Values for Forge {
    fn get(&self, space: Space, key: &str) -> storage::Result<Option<(Vec<u8>, storage::Version)>> {
        self.m.get(space, key)
    }
    fn swap(&self, space: Space, key: &str, expected: Option<&storage::Version>, new: &[u8]) -> storage::Result<storage::Version> {
        if space == Space::Branch
            && let Some(record) = self.armed.lock().unwrap().take()
        {
            self.m.swap(space, key, expected, &record)?;
            return Err(StoreError::with(ErrorKind::Io, "swap", "the forge rig wrote another record"));
        }
        let v = self.m.swap(space, key, expected, new)?;
        if space == Space::Branch {
            *self.last.lock().unwrap() = Some(new.to_vec());
        }
        Ok(v)
    }
    fn remove(&self, space: Space, key: &str) -> storage::Result<()> {
        Values::remove(&*self.m, space, key)
    }
    fn remove_if(&self, space: Space, key: &str, version: &storage::Version) -> storage::Result<()> {
        self.m.remove_if(space, key, version)
    }
    fn list(&self, space: Space, prefix: &str, after: Option<&str>, limit: usize) -> storage::Result<Vec<(String, u64)>> {
        self.m.list(space, prefix, after, limit)
    }
}

/// The result of a call on its own thread (a put gives an `ObjectId`, a
/// flush gives `()`), and the time of the clock when it returned.
type Got<T = ObjectId> = (Result<T, Error>, Duration);

/// A call (a put P, or a flush F) that runs on its own thread.
struct Pending<T = ObjectId> {
    rx: mpsc::Receiver<Got<T>>,
    id: ThreadId,
}

impl<T> Pending<T> {
    /// The result, if the call has returned.
    fn now(&self) -> Option<Got<T>> {
        self.rx.try_recv().ok()
    }

    /// The result, when the call returns within `EVENT` of real time.
    fn wait(&self) -> Option<Got<T>> {
        // real time: watchdog: the bound of the result of the put on its own thread; a put that does not return fails the test
        self.rx.recv_timeout(EVENT).ok()
    }
}

/// Two writers on one `Store` (one shared `Store::progress`), on a
/// [`Turnstile`] and a [`Spy`] clock.
struct Two {
    gate: Arc<Turnstile>,
    manual: Arc<ManualClock>,
    spy: Arc<Spy>,
    s: Store,
    a: Arc<Writer>,
    b: Arc<Writer>,
    /// The objects that the helper threads of writer A put.
    filled: Vec<Vec<u8>>,
    fillers: Vec<JoinHandle<Vec<Result<ObjectId, Error>>>>,
}

impl Two {
    fn new(t: Tuning) -> Two {
        Two::with_spy(t, false)
    }

    /// [`Two::new`] with the `whole` switch of the [`Spy`] (see `Spy::whole`).
    fn with_spy(t: Tuning, whole: bool) -> Two {
        let m = Arc::new(MemShared::new());
        Two::with_parts(t, whole, &m, m.clone())
    }

    /// [`Two::with_spy`] with the values of the store in a [`Forge`].
    fn with_forge(t: Tuning, whole: bool) -> (Two, Arc<Forge>) {
        let m = Arc::new(MemShared::new());
        let forge = Forge::new(&m);
        (Two::with_parts(t, whole, &m, forge.clone()), forge)
    }

    fn with_parts(t: Tuning, whole: bool, m: &Arc<MemShared>, values: Arc<dyn Values>) -> Two {
        let gate = Turnstile::new(m);
        let mut s = Store::new(gate.clone(), values, std::env::temp_dir());
        s.t = t;
        let manual = ManualClock::new();
        let spy = Spy::new(manual.clone(), whole);
        s.clock = spy.clone();
        let a = Arc::new(Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap());
        let b = Arc::new(Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap());
        Two { gate, manual, spy, s, a, b, filled: Vec::new(), fillers: Vec::new() }
    }

    /// Case 1 of `store_in`: a full pack of many objects (here one object
    /// each), uploaded on the thread of the put.
    fn case1() -> Two {
        Two::new(Tuning { pack_objects: 1, seals_in_flight: 2, ..Tuning::default() })
    }

    /// Case 2 of `store_in`: a large object (a pack of its own) with
    /// background uploads: the upload threads of writer A hold its two large
    /// slots. The large class starts at 8 KiB, above the default
    /// `small_object_max` (4 KiB), so the objects of writer B (1500 bytes)
    /// stay small.
    fn case2() -> Two {
        Two::new(Tuning {
            pack_objects: 1,
            seals_in_flight: 2,
            large_object_min: 8 << 10,
            large_seals_in_flight: Some(2),
            background_uploads: true,
            ..Tuning::default()
        })
    }

    /// Case 3 of `store_in`: the rig of case 1, and writer A waits for slots
    /// (`Writer::wait_for_slots`, a seed).
    fn case3() -> Two {
        let r = Two::case1();
        r.a.wait_for_slots();
        r
    }

    /// Puts `data` on writer A on a new thread named `name`, one after the
    /// other; the thread gives the results.
    fn spawn_puts(&self, name: &str, data: Vec<Vec<u8>>) -> JoinHandle<Vec<Result<ObjectId, Error>>> {
        let a = self.a.clone();
        std::thread::Builder::new().name(name.to_string()).spawn(move || data.iter().map(|d| a.put(d)).collect()).unwrap()
    }

    /// Fills the two slots of writer A with held uploads (case 1: each put
    /// after the first seals a pack, and its upload holds the thread of the
    /// put).
    fn fill_a(&mut self) {
        self.gate.hold_next(2);
        let data: Vec<Vec<u8>> = (1..=3).map(|n| noise(n, OBJECT)).collect();
        self.fillers.push(self.spawn_puts("held-1", data[..2].to_vec()));
        self.gate.wait_held(1);
        self.fillers.push(self.spawn_puts("held-2", data[2..].to_vec()));
        self.gate.wait_held(2);
        self.filled = data;
    }

    /// Fills the two large slots of writer A with held uploads (case 2: each
    /// large put returns, and an upload thread of the writer holds the
    /// upload).
    fn fill_large(&mut self) {
        self.gate.hold_next(2);
        let data: Vec<Vec<u8>> = (1..=2).map(|n| noise(n, LARGE)).collect();
        for d in &data {
            self.a.put(d).unwrap();
        }
        self.gate.wait_held(2);
        self.filled = data;
    }

    /// Starts P: a put of `data` on writer A, on its own thread.
    fn put_a(&self, data: &[u8]) -> Pending {
        self.put_a_in(data, &[])
    }

    /// [`Two::put_a`] inside the hand-back scopes `hands` on the thread of P
    /// (the first one is the outer scope).
    fn put_a_in(&self, data: &[u8], hands: &[Option<Duration>]) -> Pending {
        let (tx, rx) = mpsc::channel();
        let (a, manual, data, hands) = (self.a.clone(), self.manual.clone(), data.to_vec(), hands.to_vec());
        let h = std::thread::Builder::new()
            .name("p".to_string())
            .spawn(move || {
                let got = in_scopes(&hands, || a.put(&data));
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        Pending { rx, id: h.thread().id() }
    }

    /// [`Two::put_a`] inside a scope of the stop rule
    /// ([`storage_engine::StopEnds`]) on the thread of P.
    fn put_a_stop_ends(&self, data: &[u8]) -> Pending {
        let (tx, rx) = mpsc::channel();
        let (a, manual, data) = (self.a.clone(), self.manual.clone(), data.to_vec());
        let h = std::thread::Builder::new()
            .name("p".to_string())
            .spawn(move || {
                let _stop_ends = storage_engine::StopEnds::enter();
                let got = a.put(&data);
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        Pending { rx, id: h.thread().id() }
    }

    /// Waits until P waits for a slot. With `on_clock`, also until P has
    /// started its wait on the clock (a slice), so the clock does not move
    /// before P reads its start.
    fn wait_turn(&self, p: &Pending, on_clock: bool) {
        until(&|| "the put does not wait for a slot".to_string(), || self.a.slot_waits() >= 1);
        if on_clock {
            until(&|| "the put does not wait on the clock".to_string(), || self.spy.has_sliced(p.id));
        }
    }

    /// A tracked loop of the clock that ends one upload of writer B at
    /// `start + ROUND * k` for k in 1..=ROUNDS: B puts one object and flushes,
    /// so its pack passes the turnstile (no hold is armed then) and
    /// `Store::progress` moves.
    fn rounds_b(&self, start: Duration) -> JoinHandle<()> {
        let (manual, b, progress) = (self.manual.clone(), self.b.clone(), self.s.progress.clone());
        let (ready_tx, ready) = mpsc::channel();
        let h = std::thread::Builder::new()
            .name("the rounds of writer B".to_string())
            .spawn(move || {
                let _track = manual.track("the rounds of writer B");
                ready_tx.send(()).ok();
                for k in 1..=ROUNDS {
                    let at = start + ROUND * k;
                    let now = manual.now();
                    if at > now {
                        manual.sleep(at - now);
                    }
                    let before = progress.load(std::sync::atomic::Ordering::Acquire);
                    b.put(&noise(100 + u64::from(k), OBJECT)).unwrap();
                    b.flush().unwrap();
                    let after = progress.load(std::sync::atomic::Ordering::Acquire);
                    assert!(after > before, "round {k} of writer B ended no upload");
                }
            })
            .unwrap();
        // real time: watchdog: the script thread has its track before the clock moves
        ready.recv_timeout(EVENT).expect("the rounds of writer B have their track on the clock");
        h
    }

    /// Joins the helper threads of writer A, and gives their results.
    fn fillers_done(&mut self) -> Vec<Result<ObjectId, Error>> {
        self.fillers.drain(..).flat_map(|h| h.join().unwrap()).collect()
    }

    /// After the holds ended: each object of writer A reads back after a
    /// flush. Exactly `failed` puts of the helper threads gave the error of a
    /// failed upload.
    fn reads_back(&mut self, more: &[Vec<u8>], failed: usize) {
        self.gate.open();
        let errors: Vec<Error> = self.fillers_done().into_iter().filter_map(Result::err).collect();
        assert_eq!(errors.len(), failed, "the errors of the helper puts: {errors:?}");
        for e in &errors {
            assert!(matches!(e, Error::Store(se) if se.kind == ErrorKind::NoSpace), "{e:?}");
        }
        self.a.flush().unwrap();
        for d in self.filled.iter().chain(more) {
            assert_eq!(&self.a.get(&storage_engine::object_id(d)).unwrap(), d);
        }
    }
}

impl Drop for Two {
    /// The drop guard of the holds: also when a test fails, each held write
    /// goes on, so no thread of the test stays blocked.
    fn drop(&mut self) {
        self.gate.open();
    }
}

/// Runs `f` inside the hand-back scopes `hands` (the first one is the outer
/// scope).
fn in_scopes<T>(hands: &[Option<Duration>], f: impl FnOnce() -> T) -> T {
    match hands.split_first() {
        None => f(),
        Some((d, inner)) => {
            let _scope = HandBack::enter(*d);
            in_scopes(inner, f)
        }
    }
}

/// SC1 with progress: P waits while writer B ends an upload every 59 s for 10
/// rounds (590 s). P gets no `Busy`; when the holds end, P gives Ok.
fn ten_rounds(r: &mut Two, p: &Pending, data: &[u8], case: u32) {
    let start = r.manual.now();
    let script = r.rounds_b(start);
    for k in 1..=ROUNDS {
        r.manual.advance(ROUND);
        if let Some((got, at)) = p.now() {
            panic!("case {case}: the put gave {got:?} at {at:?} (round {k}) while writer B ended an upload every {ROUND:?}");
        }
    }
    script.join().expect("the rounds of writer B");
    r.gate.open();
    let Some((got, at)) = p.wait() else {
        panic!("case {case}: the put did not return after the held uploads ended");
    };
    let id = got.unwrap_or_else(|e| panic!("case {case}: the put gave {e:?} at {at:?} while writer B ended an upload every {ROUND:?}"));
    assert!(at >= start + ROUND * ROUNDS, "case {case}: the put returned at {at:?}, before the last round");
    assert_eq!(r.a.get(&id).unwrap(), data);
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "case {case}: a busy source counted");
    r.reads_back(&[data.to_vec()], 0);
}

/// SC1 with no progress: no upload ends from the first wait turn of P. The
/// clock moves in steps of 1 s to `start + LIMIT + 1 s`. P gives `Busy` with
/// the stall limit, it read the clock at the limit, and one `Busy` counts
/// once. Then the holds end and a new put of the same object works.
fn stall(r: &mut Two, p: &Pending, data: &[u8], case: u32) {
    let start = r.manual.now();
    for _ in 0..(LIMIT + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = p.wait() else {
        panic!("no Busy at the stall limit: the wait of case {case} has no limit");
    };
    assert!(
        matches!(got, Err(Error::Busy(d)) if d == LIMIT),
        "case {case}: the put gave {got:?} at {at:?}; it must give Busy({LIMIT:?}) at the stall limit"
    );
    assert_eq!(
        r.spy.first_read_from(p.id, start + LIMIT),
        Some(start + LIMIT),
        "case {case}: the put did not read the clock at the stall limit"
    );
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
    // The #851 rule: the new put comes after the engine counted the ends of
    // the two held uploads, not only after their writes ended in the
    // backend. Since plan 71-18 a put in that gap starts in the state of the
    // give-up of P and gives `Busy` at once (seen once on Linux).
    let given_up = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    r.gate.open();
    until(&|| "the engine did not count the ends of the two held uploads".to_string(), || r.s.progress.load(std::sync::atomic::Ordering::Acquire) >= given_up + 2);
    let id = r.a.put(data).unwrap();
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data.to_vec()], 0);
}

// ── SC1, case 1: a full pack of many objects ─────────────────────────────────

#[test]
fn sc1_case1_a_put_waits_through_ten_rounds_of_store_progress() {
    let _dog = watchdog("sc1_case1_a_put_waits_through_ten_rounds_of_store_progress", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(10, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    ten_rounds(&mut r, &p, &data, 1);
    // SC4: the engine default (no scope) has no hand-back.
    assert_eq!(r.a.slot_yields(), 0, "a put with no hand-back scope handed back");
}

#[test]
fn sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(11, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    stall(&mut r, &p, &data, 1);
}

// ── SC1, case 2: a large object with background uploads ──────────────────────

/// A guard: on the base the wait of case 2 has no limit, so P waits through
/// the ten rounds.
#[test]
fn sc1_case2_a_large_put_waits_through_ten_rounds_of_store_progress() {
    let _dog = watchdog("sc1_case2_a_large_put_waits_through_ten_rounds_of_store_progress", DOG);
    let mut r = Two::case2();
    r.fill_large();
    let data = noise(20, LARGE);
    let p = r.put_a(&data);
    // The base waits off the clock in case 2: there is no slice to wait for.
    r.wait_turn(&p, false);
    ten_rounds(&mut r, &p, &data, 2);
    assert_eq!(r.a.slot_yields(), 0, "a put with no hand-back scope handed back");
}

#[test]
fn sc1_case2_a_large_put_gives_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("sc1_case2_a_large_put_gives_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case2();
    r.fill_large();
    let data = noise(21, LARGE);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    stall(&mut r, &p, &data, 2);
}

// ── SC1, case 3: a writer that waits for slots (backpressure) ────────────────

/// A guard: on the base the wait of case 3 has no limit, so P waits through
/// the ten rounds.
#[test]
fn sc1_case3_a_backpressure_put_waits_through_ten_rounds_of_store_progress() {
    let _dog = watchdog("sc1_case3_a_backpressure_put_waits_through_ten_rounds_of_store_progress", DOG);
    let mut r = Two::case3();
    r.fill_a();
    let data = noise(30, OBJECT);
    let p = r.put_a(&data);
    // The base waits off the clock in case 3: there is no slice to wait for.
    r.wait_turn(&p, false);
    ten_rounds(&mut r, &p, &data, 3);
    assert_eq!(r.a.slot_yields(), 0, "a put with no hand-back scope handed back");
}

#[test]
fn sc1_case3_a_backpressure_put_gives_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("sc1_case3_a_backpressure_put_gives_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case3();
    r.fill_a();
    let data = noise(31, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    stall(&mut r, &p, &data, 3);
}

// ── SC2: the wakes of a waiting put (case-1 rig, the clock does not move) ────

/// A guard: an upload end wakes the waiting put, which takes the free slot.
/// The rig is the one of the notify tests (D-05): a clock whose slices last
/// until a wake, a stall limit of 1 h and a wake cap of 1 h. So only the
/// notify of the upload end can end the wait in time.
#[test]
fn sc2_a_waiting_put_wakes_at_an_upload_end_with_no_clock_move() {
    let _dog = watchdog("sc2_a_waiting_put_wakes_at_an_upload_end_with_no_clock_move", DOG);
    let mut r = Two::with_spy(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_secs(3600));
    r.fill_a();
    let data = noise(40, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    r.gate.release_one();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the upload end");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(std::slice::from_ref(&data), 0);
}

/// A guard: an upload failure wakes the waiting put; it takes the failed
/// pack and uploads it again on its own thread (no hold is armed then), and
/// then puts its object. The rig is the one of the notify tests (D-05), so
/// only the notify of the failed upload can end the wait in time.
#[test]
fn sc2_a_waiting_put_wakes_at_an_upload_failure_and_uploads_the_pack_again() {
    let _dog = watchdog("sc2_a_waiting_put_wakes_at_an_upload_failure_and_uploads_the_pack_again", DOG);
    let mut r = notify_rig();
    r.fill_a();
    let data = noise(41, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    let before = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    r.gate.fail_one();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the upload failure");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    let after = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    // The failed upload, the upload again of its pack and the upload of the
    // pack that the put of P sealed.
    assert!(after >= before + 3, "progress went from {before} to {after}");
    assert_eq!(r.a.get(&id).unwrap(), data);
    // The helper put whose upload failed gives the error.
    r.reads_back(std::slice::from_ref(&data), 1);
}

/// Another writer takes branch "a" of writer A by force (as the
/// `--force-takeover` open of another process). Writer A sees it at its
/// next call that reads the lease (`renew`, `hold`, a commit).
fn take_a(r: &Two) -> Writer {
    let take = storage_engine::Take { force: true, ..storage_engine::Take::plain() };
    Writer::open_branch_with(&r.s, "a", &mut |_, _| Ok(()), &take).unwrap()
}

/// The rig of the notify tests of ENG-02 (D-05): the case-1 rig on a clock
/// whose slices last until a wake (the `Spy` with `whole` on), with a stall
/// limit of 1 h and a wake cap of 1 h. A waiter that gets no notify sleeps
/// for an hour, so the event bound of the test fails at once.
fn notify_rig() -> Two {
    let r = Two::with_spy(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_secs(3600));
    r
}

#[test]
fn sc2_a_waiting_put_wakes_at_a_lost_lease_with_no_clock_move() {
    let _dog = watchdog("sc2_a_waiting_put_wakes_at_a_lost_lease_with_no_clock_move", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(42, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    let events = r.a.slot_events();
    // Another writer takes branch "a" by force; the renewal of writer A then
    // finds that its lease is lost.
    let other = take_a(&r);
    assert!(matches!(r.a.renew(), Err(Error::LeaseLost)));
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the lost lease");
    };
    assert!(matches!(got, Err(Error::LeaseLost)), "the put gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.a.slot_events(), events + 1, "the lost lease did not move the event count once");
    r.gate.open();
    r.fillers_done();
    drop(other);
}

/// D-05: a lost lease adds 1 to the event count of the slot wait once, also
/// with no waiter. A second call that meets the lost lease adds nothing.
#[test]
fn eng02_a_lost_lease_moves_the_event_count() {
    let _dog = watchdog("eng02_a_lost_lease_moves_the_event_count", DOG);
    let r = Two::case1();
    let events = r.a.slot_events();
    let other = take_a(&r);
    assert_eq!(r.a.slot_events(), events, "the take-over alone moved the event count of writer A");
    assert!(matches!(r.a.renew(), Err(Error::LeaseLost)));
    assert_eq!(r.a.slot_events(), events + 1, "the lost lease did not move the event count once");
    assert!(matches!(r.a.renew(), Err(Error::LeaseLost)));
    assert_eq!(r.a.slot_events(), events + 1, "a second call that met the lost lease moved the event count");
    drop(other);
}

/// D-05, D-06: the lost lease wakes the waiting put by its notify. The rig
/// sleeps for an hour with no notify (see `notify_rig`); here the put ends
/// with `LeaseLost` within the event bound, with no move of the clock.
#[test]
fn eng02_a_lost_lease_wakes_the_waiter_by_its_notify() {
    let _dog = watchdog("eng02_a_lost_lease_wakes_the_waiter_by_its_notify", DOG);
    let mut r = notify_rig();
    r.fill_a();
    let p = r.put_a(&noise(43, OBJECT));
    r.wait_turn(&p, true);
    let t = r.manual.now();
    let other = take_a(&r);
    assert!(matches!(r.a.renew(), Err(Error::LeaseLost)));
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the lost lease: no notify woke it (its slice lasts an hour)");
    };
    assert!(matches!(got, Err(Error::LeaseLost)), "the put gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.gate.open();
    r.fillers_done();
    drop(other);
}

/// D-06: a call other than `renew` that meets the lost lease under `held`
/// wakes the waiting put too. Here `Writer::hold` of a tag: its swap of the
/// lease finds the record of the other writer. It does not wait for the
/// held uploads. The rig is the one of the notify test, so only the notify
/// can end the wait in time.
#[test]
fn eng02_a_lost_lease_seen_by_another_call_wakes_the_waiter() {
    let _dog = watchdog("eng02_a_lost_lease_seen_by_another_call_wakes_the_waiter", DOG);
    let mut r = notify_rig();
    // A tag of writer B, made before any hold is armed.
    let root = r.b.put(&noise(44, OBJECT)).unwrap();
    r.b.publish("t", root, 0, b"").unwrap();
    r.fill_a();
    let p = r.put_a(&noise(45, OBJECT));
    r.wait_turn(&p, true);
    let t = r.manual.now();
    let events = r.a.slot_events();
    let other = take_a(&r);
    assert!(matches!(r.a.hold("t"), Err(Error::LeaseLost)), "the hold did not meet the lost lease");
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the lost lease that a hold met");
    };
    assert!(matches!(got, Err(Error::LeaseLost)), "the put gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.a.slot_events(), events + 1, "the lost lease did not move the event count once");
    r.gate.open();
    r.fillers_done();
    drop(other);
}

// ── ENG-02: the close flag and the event count (Plan 70-05) ──────────────────

/// IN-03 of the Phase 70 review: a commit that finds another head under
/// the lease of its writer gives `LeaseLost`, and it wakes a put that waits
/// for a slot, as each other exit at a lost lease does (D-06). The rig is
/// the one of the notify tests, so only the notify can end the wait in time.
///
/// The commit C of writer A reads the head (commit two) and is held in the
/// write of its pack list. Then the slots of A fill, and P waits. A renewal
/// of A writes the record of commit one (its lease, an older head) and
/// gets an error, so A does not know the result. C then reads the record
/// again, finds the older head, and gives `LeaseLost`.
#[test]
fn eng02_a_commit_that_finds_another_head_wakes_the_waiter() {
    let _dog = watchdog("eng02_a_commit_that_finds_another_head_wakes_the_waiter", DOG);
    let (mut r, forge) = Two::with_forge(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_secs(3600));
    let one = r.a.put(&noise(70, OBJECT)).unwrap();
    r.a.commit(one, 0, b"one").unwrap();
    let first = forge.last_branch_record();
    let two = r.a.put(&noise(71, OBJECT)).unwrap();
    r.a.commit(two, 0, b"two").unwrap();
    let three = r.a.put(&noise(72, OBJECT)).unwrap();
    r.gate.hold_next_snap();
    let (tx, committed) = mpsc::channel();
    let a = r.a.clone();
    let c = std::thread::Builder::new().name("commit".to_string()).spawn(move || tx.send(a.commit(three, 0, b"three")).ok()).unwrap();
    r.gate.wait_snap_held();
    r.fill_a();
    let p = r.put_a(&noise(73, OBJECT));
    r.wait_turn(&p, true);
    let t = r.manual.now();
    forge.arm(first);
    let renewed = r.a.renew();
    assert!(matches!(renewed, Err(Error::Store(ref e)) if e.kind == ErrorKind::Io), "the renewal gave {renewed:?}");
    assert!(p.now().is_none(), "the put ended before the commit");
    r.gate.release_snap();
    // real time: watchdog: the bound of the result of the commit on its own thread
    let got = committed.recv_timeout(EVENT).expect("the commit did not return");
    assert!(matches!(got, Err(Error::LeaseLost)), "the commit gave {got:?}");
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the lost lease that the commit found: no notify woke it (its slice lasts an hour)");
    };
    assert!(matches!(got, Err(Error::LeaseLost)), "the put gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.gate.open();
    r.fillers_done();
    c.join().unwrap();
}

/// D-07: the close flag wakes the waiting put by its notify (the rig of
/// `notify_rig`: with no notify it sleeps for an hour). The put ends with
/// `Stopped` within the event bound, with no move of the clock. When the
/// flag is cleared, the writer works again.
#[test]
fn eng02_a_close_flag_wakes_the_waiter_by_its_notify() {
    let _dog = watchdog("eng02_a_close_flag_wakes_the_waiter_by_its_notify", DOG);
    let mut r = Two::with_spy(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_secs(3600));
    r.fill_a();
    let p = r.put_a(&noise(60, OBJECT));
    r.wait_turn(&p, true);
    let t = r.manual.now();
    r.a.set_closing(true);
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the close flag: no notify woke it (its slice lasts an hour)");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the put gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.a.set_closing(false);
    r.reads_back(&[], 0);
}

/// D-07 and the Deferred rule: `flush` does not read the close flag. With the
/// flag set and two held uploads, a flush on another thread waits; when the
/// hold ends, it gives Ok and each object reads back.
#[test]
fn eng02_flush_does_not_read_the_close_flag() {
    let _dog = watchdog("eng02_flush_does_not_read_the_close_flag", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.a.set_closing(true);
    let (tx, rx) = mpsc::channel();
    let a = r.a.clone();
    let flusher = std::thread::Builder::new().name("flush".to_string()).spawn(move || tx.send(a.flush()).ok()).unwrap();
    until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() >= 1 || flusher.is_finished());
    r.gate.open();
    // real time: watchdog: the bound of the result of the flush on its own thread; a flush that does not return fails the test
    let got = rx.recv_timeout(EVENT).expect("the flush did not return after the held uploads ended");
    assert!(got.is_ok(), "the flush gave {got:?} with the close flag set: flush must not read it");
    flusher.join().unwrap();
    r.reads_back(&[], 0);
}

/// D-05: an upload end with Ok and an upload end with an error each add 1 to
/// the event count.
#[test]
fn eng02_an_upload_end_moves_the_event_count() {
    let _dog = watchdog("eng02_an_upload_end_moves_the_event_count", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let events = r.a.slot_events();
    r.gate.release_one();
    until(&|| format!("the upload end with Ok did not move the event count: {} from {events}", r.a.slot_events()), || r.a.slot_events() == events + 1);
    r.gate.fail_one();
    until(&|| format!("the upload end with an error did not move the event count: {} from {events}", r.a.slot_events()), || r.a.slot_events() == events + 2);
    // The helper put whose upload failed gives the error.
    r.reads_back(&[], 1);
}

/// D-05: a panicked upload (a background upload of a large pack whose write
/// panics) adds 1 to the event count. The next flush gives the error of the
/// upload, and the flush after it uploads the pack again.
#[test]
fn eng02_a_panicked_upload_moves_the_event_count() {
    let _dog = watchdog("eng02_a_panicked_upload_moves_the_event_count", DOG);
    let r = Two::case2();
    let events = r.a.slot_events();
    r.gate.panic_next_upload();
    let data = noise(61, LARGE);
    r.a.put(&data).unwrap();
    until(&|| format!("the panicked upload did not move the event count: {} from {events}", r.a.slot_events()), || r.a.slot_events() == events + 1);
    assert!(r.a.flush().is_err(), "the flush did not give the error of the panicked upload");
    r.a.flush().unwrap();
    assert_eq!(r.a.get(&storage_engine::object_id(&data)).unwrap(), data);
}

/// D-05: each change of the close flag adds 1 to the event count.
#[test]
fn eng02_a_change_of_the_close_flag_moves_the_event_count() {
    let r = Two::case1();
    let events = r.a.slot_events();
    r.a.set_closing(true);
    assert_eq!(r.a.slot_events(), events + 1, "setting the close flag did not move the event count");
    r.a.set_closing(false);
    assert_eq!(r.a.slot_events(), events + 2, "clearing the close flag did not move the event count");
}

/// SC3, D-09: a put that waits for a slot holds no lock that a renewal
/// needs. The rig is the one of the notify tests: the slice of the waiter
/// lasts until a wake, up to an hour. So a lock that the waiter keeps across
/// its slice blocks the renewal for an hour, and the event bound fails. Here
/// the renewal on another thread gives Ok at once, the put still waits, and
/// it gives Ok when the hold ends.
#[test]
fn sc3_a_renewal_does_not_wait_behind_a_put_that_waits_for_a_slot() {
    let _dog = watchdog("sc3_a_renewal_does_not_wait_behind_a_put_that_waits_for_a_slot", DOG);
    let mut r = Two::with_spy(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_secs(3600));
    r.fill_a();
    let data = noise(62, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let (tx, rx) = mpsc::channel();
    let a = r.a.clone();
    let renewal = std::thread::Builder::new().name("renew".to_string()).spawn(move || tx.send(a.renew()).ok()).unwrap();
    // real time: watchdog: the bound of the renewal on its own thread; a renewal that waits behind the put fails the test
    let got = rx.recv_timeout(EVENT).expect("the renewal did not return while a put waited for a slot: the put holds a lock that the renewal needs");
    assert!(got.is_ok(), "the renewal gave {got:?}");
    renewal.join().unwrap();
    if let Some((got, at)) = p.now() {
        panic!("the put gave {got:?} at {at:?} with no event");
    }
    r.gate.open();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end after the held uploads ended");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data], 0);
}

// ── ENG-03: the hand-back of a caller with a park ────────────────────────────

/// The hand-back of the scope of P in the ENG-03 tests.
const HAND_BACK: Duration = Duration::from_secs(5);

/// A put in a hand-back scope of 5 s (case 1, no progress) gives
/// `Busy(5 s)` at exactly 5 s after its first wait turn: it read the clock
/// at that time, and the hand-back counts once on `busy.slot_wait` and once
/// on `slot_yields`. After the holds end, a new put of the object works.
#[test]
fn eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back() {
    let _dog = watchdog("eng03_a_put_in_a_hand_back_scope_gives_busy_at_exactly_the_hand_back", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(20, OBJECT);
    let p = r.put_a_in(&data, &[Some(HAND_BACK)]);
    r.wait_turn(&p, true);
    let start = r.manual.now();
    for _ in 0..(HAND_BACK + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = p.wait() else {
        panic!("the put did not hand back at {HAND_BACK:?}");
    };
    assert!(
        matches!(got, Err(Error::Busy(d)) if d == HAND_BACK),
        "the put gave {got:?} at {at:?}; it must give Busy({HAND_BACK:?}) at the hand-back"
    );
    assert_eq!(r.spy.first_read_from(p.id, start + HAND_BACK), Some(start + HAND_BACK), "the put did not read the clock at the hand-back");
    assert_eq!(r.a.slot_yields(), 1, "the hand-back did not count on slot_yields");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
    r.gate.open();
    let id = r.a.put(&data).unwrap();
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data], 0);
}

/// A scope of `None` inside a scope of 5 s has no hand-back: the put waits
/// past 5 s (it reads the clock at 6 s and has not returned), and gives Ok
/// when the holds end. No hand-back counts.
#[test]
fn eng03_a_scope_of_none_inside_a_scope_has_no_hand_back() {
    let _dog = watchdog("eng03_a_scope_of_none_inside_a_scope_has_no_hand_back", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(21, OBJECT);
    let p = r.put_a_in(&data, &[Some(HAND_BACK), None]);
    r.wait_turn(&p, true);
    let start = r.manual.now();
    let past = start + HAND_BACK + STEP;
    for _ in 0..(HAND_BACK + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    until(&|| format!("the put did not read the clock at {past:?}"), || r.spy.first_read_from(p.id, past).is_some());
    if let Some((got, at)) = p.now() {
        panic!("the put gave {got:?} at {at:?}: a scope of None has no hand-back");
    }
    r.gate.open();
    let Some((got, at)) = p.wait() else {
        panic!("the put did not return after the held uploads ended");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?} with no hand-back"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    assert_eq!(r.a.slot_yields(), 0, "a put with no hand-back counted on slot_yields");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "a busy source counted");
    r.reads_back(&[data], 0);
}

// ── The rules of the one wait turn (Plan 70-03) ──────────────────────────────

/// D-01: the stall and a hand-back of the same length end at the same turn;
/// the stall is checked first, so the tie goes to the stall. The put gives
/// `Busy(LIMIT)` at exactly the limit, and no hand-back counts.
#[test]
fn eng01_a_tie_of_the_stall_and_the_hand_back_goes_to_the_stall() {
    let _dog = watchdog("eng01_a_tie_of_the_stall_and_the_hand_back_goes_to_the_stall", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(50, OBJECT);
    let p = r.put_a_in(&data, &[Some(LIMIT)]);
    r.wait_turn(&p, true);
    stall(&mut r, &p, &data, 1);
    assert_eq!(r.a.slot_yields(), 0, "the tie went to the hand-back");
}

/// D-04 of Phase 70, kept by D-02 of Phase 73.1: with no scope of the stop
/// rule (the engine default), the slot wait does not read the stop flag. A
/// stop of the store (the own part, as at the end of a mount) does not end
/// it; an upload end does, with no move of the clock, and the put gives Ok
/// (not `Stopped`).
#[test]
fn eng01_the_slot_wait_does_not_end_at_the_stop_flag() {
    let _dog = watchdog("eng01_the_slot_wait_does_not_end_at_the_stop_flag", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.s.stop.stop_own();
    let data = noise(51, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    if let Some((got, at)) = p.now() {
        panic!("the put gave {got:?} at {at:?}: the stop flag must not end the slot wait");
    }
    r.gate.release_one();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the upload end");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}: the stop flag must not end the slot wait"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(std::slice::from_ref(&data), 0);
}

/// Plan 72-10: in a scope of the stop rule ([`storage_engine::StopEnds`], the
/// locked fallback step of a write in `slicefs`), a stop of the store ends
/// the slot wait at its next turn, with no move of the clock: the put gives
/// `Stopped`. The stop exit counts no `slot_wait` and marks no give-up, so a
/// later wait on the store keeps its whole stall limit.
#[test]
fn eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule() {
    let _dog = watchdog("eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(53, OBJECT);
    let p = r.put_a_stop_ends(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    if let Some((got, at)) = p.now() {
        panic!("the put gave {got:?} at {at:?} before the stop");
    }
    let busy = r.s.busy.snapshot().slot_wait;
    r.s.stop.stop_own();
    let Some((got, at)) = p.wait() else {
        panic!("the put in the scope of the stop rule did not end at the stop");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the put gave {got:?}: the stop must end it with Stopped");
    assert_eq!(at, t, "the clock moved before the put ended");
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.s.busy.snapshot().slot_wait, busy, "the stop exit counted a slot_wait");
    assert!(!r.s.in_give_up_at(r.s.activity()), "the stop exit marked a give-up");
    r.reads_back(&[], 0);
}

/// Plan 72-10: a put that enters the scope of the stop rule when the stop
/// flag is already set ends at its first wait turn with `Stopped`; a put
/// with a free slot is not touched by the scope and gives Ok.
#[test]
fn eng01_the_stop_rule_ends_only_a_wait_and_ends_it_at_the_first_turn() {
    let _dog = watchdog("eng01_the_stop_rule_ends_only_a_wait_and_ends_it_at_the_first_turn", DOG);
    let mut r = Two::case1();
    r.s.stop.stop_own();
    let free = noise(54, OBJECT);
    {
        let _stop_ends = storage_engine::StopEnds::enter();
        r.a.put(&free).expect("a put with a free slot gives Ok in the scope of the stop rule");
    }
    r.fill_a();
    let t = r.manual.now();
    let data = noise(55, OBJECT);
    let p = r.put_a_stop_ends(&data);
    let Some((got, at)) = p.wait() else {
        panic!("the put in the scope of the stop rule did not end at its first turn");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the put gave {got:?}");
    assert_eq!(at, t, "the clock moved");
    r.reads_back(std::slice::from_ref(&free), 0);
}

/// D-03: each slice of the wait blocks at most the wake cap of the writer.
/// The store clock gives the whole time that is left (as the system clock
/// does), the stall limit is 1 h and the cap is 1 ms: the put looks again
/// many times with no event and no move of the clock. No real slice of 1 s
/// runs. Then an upload ends and the put gives Ok.
#[test]
fn eng01_a_slot_wait_looks_again_at_the_wake_cap_of_the_writer() {
    let _dog = watchdog("eng01_a_slot_wait_looks_again_at_the_wake_cap_of_the_writer", DOG);
    let mut r = Two::with_spy(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: Duration::from_secs(3600), ..Tuning::default() }, true);
    r.a.set_slot_wake(Duration::from_millis(1));
    r.fill_a();
    let data = noise(52, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let t = r.manual.now();
    let turns = r.a.slot_waits();
    until(&|| format!("the put did not look again at the wake cap: {} turns from {turns}", r.a.slot_waits()), || r.a.slot_waits() >= turns + 2);
    assert_eq!(r.manual.now(), t, "the clock moved");
    if let Some((got, at)) = p.now() {
        panic!("the put gave {got:?} at {at:?} with no event");
    }
    r.gate.release_one();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the upload end");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(std::slice::from_ref(&data), 0);
}

/// D-03: the default wake cap of a writer is 1 s (`chunk_store::sync::WAKE`).
#[test]
fn eng01_the_default_wake_cap_is_one_second() {
    let r = Two::case1();
    assert_eq!(r.a.slot_wake(), Duration::from_secs(1));
}

/// The hand-back of the ENG-03 tests of cases 2 and 3 (the `SLOT_YIELD` of a
/// mount).
const YIELD: Duration = Duration::from_secs(10);

/// ENG-03 in one case: P waits in a hand-back scope of 10 s with no progress.
/// It gives `Busy(10 s)` at exactly 10 s after its first wait turn, and the
/// hand-back counts once on `slot_yields` and once on `busy.slot_wait`.
fn hands_back(mut r: Two, data: &[u8], case: u32) {
    let p = r.put_a_in(data, &[Some(YIELD)]);
    r.wait_turn(&p, true);
    let start = r.manual.now();
    for _ in 0..(YIELD + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = p.wait() else {
        panic!("case {case}: the put did not hand back at {YIELD:?}");
    };
    assert!(matches!(got, Err(Error::Busy(d)) if d == YIELD), "case {case}: the put gave {got:?} at {at:?}; it must give Busy({YIELD:?})");
    assert_eq!(r.spy.first_read_from(p.id, start + YIELD), Some(start + YIELD), "case {case}: the put did not read the clock at the hand-back");
    assert_eq!(r.a.slot_yields(), 1, "case {case}: the hand-back did not count on slot_yields");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() }, "case {case}");
    r.gate.open();
    let id = r.a.put(data).unwrap();
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data.to_vec()], 0);
}

/// ENG-03 / SC4: a large put (case 2) and a backpressure put (case 3) hand
/// back in a scope, as a put of case 1 does.
#[test]
fn eng03_a_large_put_and_a_backpressure_put_hand_back_in_a_scope() {
    let _dog = watchdog("eng03_a_large_put_and_a_backpressure_put_hand_back_in_a_scope", DOG);
    let mut r = Two::case2();
    r.fill_large();
    hands_back(r, &noise(53, LARGE), 2);
    let mut r = Two::case3();
    r.fill_a();
    hands_back(r, &noise(54, OBJECT), 3);
}

/// Owner answer Q3 of Phase 71 (before, the Deferred rule: `flush` waited
/// with no limit). Writer A has two held uploads and an open pack; its flush
/// waits for a slot (row 1). While writer B ends an upload every 59 s for 10
/// rounds (590 s), the flush waits on, past many stall limits. After the last
/// round no upload ends, and the flush gives `Busy(LIMIT)` at exactly one
/// stall limit after the last upload end. After the holds end, each object
/// reads back.
#[test]
fn eng01_a_flush_waits_while_uploads_end_and_gives_busy_at_the_stall() {
    let _dog = watchdog("eng01_a_flush_waits_while_uploads_end_and_gives_busy_at_the_stall", DOG);
    let mut r = Two::case1();
    r.fill_a();
    assert_eq!(r.a.slot_waits(), 0);
    let f = r.flush_a();
    // The flush is at its wait for a slot, on the clock, before the clock
    // moves.
    until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() >= 1);
    let sliced = r.waits_on_clock(f.id);
    let start = r.manual.now();
    let script = r.rounds_b(start);
    for k in 1..=ROUNDS {
        r.manual.advance(ROUND);
        if let Some((got, at)) = f.now() {
            panic!("the flush gave {got:?} at {at:?} (round {k}) while writer B ended an upload every {ROUND:?}");
        }
    }
    script.join().expect("the rounds of writer B");
    // A clock read of the flush after the last round: the turn of that read
    // has the count of the last upload end in its snapshot (#853), so the
    // stall counts from the time of the last round.
    let last = r.manual.now();
    let reads = r.spy.reads_of(f.id);
    let read_after = soon(|| r.spy.reads_of(f.id) > reads);
    for _ in 0..(LIMIT + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = f.wait() else {
        panic!("no Busy at the stall limit after the last upload end: the flush wait has no limit");
    };
    assert!(sliced, "the flush did not wait on the clock before the clock moved");
    assert!(read_after, "the flush did not read the clock after the last round");
    assert!(matches!(got, Err(Error::Busy(d)) if d == LIMIT), "the flush gave {got:?} at {at:?}; it must give Busy({LIMIT:?}) one stall limit after the last upload end");
    assert_eq!(r.spy.first_read_from(f.id, last + LIMIT), Some(last + LIMIT), "the flush did not read the clock at the stall limit");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
    r.reads_back(&[], 0);
}

// ── ENG-02: the put with no wait and the wait for an event (Plan 70-06) ──────

/// The count of compressor takes of the codecs of the store, so of the
/// compressions of objects up to 1 MiB.
fn compressions(r: &Two) -> u64 {
    let c = r.s.codecs.stats().compress;
    c.hits + c.misses
}

/// D-08, RESEARCH Pitfall 4: `try_put` of a large object with the large
/// slots full gives `NoSlot { large: true }` and changes nothing: the object
/// is not in the store (also after the holds end and a flush), the event
/// count and the slot waits did not move, and a later put stores it in one
/// new large pack.
#[test]
fn eng02_try_put_gives_no_slot_and_changes_nothing() {
    let _dog = watchdog("eng02_try_put_gives_no_slot_and_changes_nothing", DOG);
    let mut r = Two::case2();
    r.fill_large();
    let data = noise(70, LARGE);
    let id = storage_engine::object_id(&data);
    let (events, waits) = (r.a.slot_events(), r.a.slot_waits());
    assert_eq!(r.a.try_put(&data).unwrap(), Put::NoSlot { large: true });
    assert!(matches!(r.a.get(&id), Err(Error::Missing(_))), "the object of the try is in the store");
    assert_eq!(r.a.slot_events(), events, "the try moved the event count");
    assert_eq!(r.a.slot_waits(), waits, "the try waited for a slot");
    r.gate.open();
    r.a.flush().unwrap();
    assert!(matches!(r.a.get(&id), Err(Error::Missing(_))), "the object of the try is in the store after a flush");
    let packs = r.gate.m.pack_count();
    assert_eq!(r.a.put(&data).unwrap(), id);
    r.a.flush().unwrap();
    assert_eq!(r.gate.m.pack_count(), packs + 1, "the later put did not store the object in one new large pack");
    r.reads_back(&[data], 0);
}

/// D-08, RESEARCH Pitfall 4: the try of a large object finds the large slots
/// full before it compresses. The object compresses; a put of it after the
/// holds end takes a compressor, so the count is a true test.
#[test]
fn eng02_try_put_of_a_large_object_gives_no_slot_before_the_compression() {
    let _dog = watchdog("eng02_try_put_of_a_large_object_gives_no_slot_before_the_compression", DOG);
    let mut r = Two::case2();
    r.fill_large();
    let data: Vec<u8> = (0..LARGE).map(|i| (i % 7) as u8).collect();
    let before = compressions(&r);
    assert_eq!(r.a.try_put(&data).unwrap(), Put::NoSlot { large: true });
    assert_eq!(compressions(&r), before, "the try compressed the object before it found the large slots full");
    r.gate.open();
    r.a.flush().unwrap();
    let before = compressions(&r);
    let id = r.a.put(&data).unwrap();
    assert!(compressions(&r) > before, "a put of the object does not compress it: the count does not test the rule");
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data], 0);
}

/// D-08: `try_put` of an object that is not large gives `NoSlot { large:
/// false }` where a put waits: the open pack is full and both slots of the
/// packs of many objects hold uploads (case 1). Nothing is stored.
#[test]
fn eng02_try_put_of_a_small_object_gives_no_slot_where_a_put_waits() {
    let _dog = watchdog("eng02_try_put_of_a_small_object_gives_no_slot_where_a_put_waits", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(71, OBJECT);
    let id = storage_engine::object_id(&data);
    let waits = r.a.slot_waits();
    assert_eq!(r.a.try_put(&data).unwrap(), Put::NoSlot { large: false });
    assert_eq!(r.a.slot_waits(), waits, "the try waited for a slot");
    assert!(matches!(r.a.get(&id), Err(Error::Missing(_))), "the object of the try is in the store");
    r.gate.open();
    r.fillers_done();
    r.a.flush().unwrap();
    assert!(matches!(r.a.get(&id), Err(Error::Missing(_))), "the object of the try is in the store after a flush");
    r.reads_back(&[], 0);
}

/// D-05, D-08: `wait_slot_event` returns at once when the event count moved
/// since `seen`, also when the slots of its kind stay full. Here the large
/// slots hold uploads; an upload of a pack of many objects of the same writer
/// ends (an event that frees no large slot). The rig is the one of the
/// notify tests (a slice lasts until a wake, up to an hour), so a wait that
/// does not see the event does not return in time. The clock does not move.
#[test]
fn eng02_wait_slot_event_returns_at_once_after_an_event_since_seen() {
    let _dog = watchdog("eng02_wait_slot_event_returns_at_once_after_an_event_since_seen", DOG);
    let mut r = Two::with_spy(
        Tuning {
            pack_objects: 1,
            seals_in_flight: 2,
            large_object_min: 8 << 10,
            large_seals_in_flight: Some(2),
            background_uploads: true,
            slot_stall: Duration::from_secs(3600),
            ..Tuning::default()
        },
        true,
    );
    r.a.set_slot_wake(Duration::from_secs(3600));
    r.fill_large();
    let seen = r.a.slot_events();
    // The second put seals the first object in a pack of its own kind and
    // uploads it on this thread (no hold is armed then).
    for n in 0..2 {
        r.a.put(&noise(72 + n, OBJECT)).unwrap();
    }
    assert!(r.a.slot_events() > seen, "the upload of the pack of many objects did not move the event count");
    let t = r.manual.now();
    let (tx, rx) = mpsc::channel();
    let a = r.a.clone();
    let waiter = std::thread::Builder::new()
        .name("wait".to_string())
        .spawn(move || {
            let mut w = SlotWait::default();
            tx.send(a.wait_slot_event(seen, true, &mut w)).ok();
        })
        .unwrap();
    // real time: watchdog: the bound of the result of the wait on its own thread; a wait that does not see the event fails the test
    let got = rx.recv_timeout(EVENT).expect("wait_slot_event did not return after an event since seen (the large slots stay full)");
    assert!(got.is_ok(), "the wait gave {got:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    waiter.join().unwrap();
    r.reads_back(&[], 0);
}

// ── Owner answer Q3 of Phase 71: the waits of `flush` end at the stall ───────

/// Waits (real time, at most 5 s) until `cond` is true, and gives false at
/// the bound. A test uses it as a soft gate before it moves the clock: a
/// wait with no clock never slices, and the test then fails at its result
/// with the reason of the missing rule, not here.
fn soon(mut cond: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if cond() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        // real time: event poll: a wait of a flush on the clock; false at the bound, and the test then fails at its result
        std::thread::sleep(Duration::from_millis(2));
    }
}

impl Two {
    /// Row 2 of the flush waits: `n` helper threads (at most 2) each put one
    /// object on writer A and flush. Each flush seals the open pack and
    /// uploads it on its helper thread, where the upload holds. After it the
    /// open packs of writer A are empty: a flush of writer A seals nothing,
    /// makes no slot wait and no upload of its own, and waits only in its
    /// final loop for the packs of the helpers.
    fn seal_a(&mut self, n: usize) {
        self.gate.hold_next(n);
        for k in 1..=n {
            let d = noise(200 + k as u64, OBJECT);
            let (a, put) = (self.a.clone(), d.clone());
            let h = std::thread::Builder::new()
                .name(format!("sealed-{k}"))
                .spawn(move || {
                    let got = a.put(&put);
                    let flushed = a.flush().map(|()| storage_engine::object_id(&put));
                    vec![got, flushed]
                })
                .unwrap();
            self.fillers.push(h);
            self.gate.wait_held(k);
            self.filled.push(d);
        }
    }

    /// Starts F: a flush of writer A on its own thread.
    fn flush_a(&self) -> Pending<()> {
        let (tx, rx) = mpsc::channel();
        let (a, manual) = (self.a.clone(), self.manual.clone());
        let h = std::thread::Builder::new()
            .name("flush".to_string())
            .spawn(move || {
                let got = a.flush();
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        Pending { rx, id: h.thread().id() }
    }

    /// [`Two::flush_a`] inside a scope of the stop rule
    /// ([`storage_engine::StopEnds`]) on the thread of F (the mirror of
    /// [`Two::put_a_stop_ends`]).
    fn flush_a_stop_ends(&self) -> Pending<()> {
        self.flush_a_in(&[], true)
    }

    /// [`Two::flush_a`] inside the hand-back scopes `hands` on the thread of
    /// F (the first one is the outer scope), and with `stop_ends` inside a
    /// scope of the stop rule too (the mirror of [`Two::put_a_in`]).
    fn flush_a_in(&self, hands: &[Option<Duration>], stop_ends: bool) -> Pending<()> {
        self.call_a_in("flush", hands, stop_ends, |a| a.flush())
    }

    /// Runs `call` on writer A on a new thread named `name`, inside the
    /// hand-back scopes `hands` and, with `stop_ends`, inside a scope of the
    /// stop rule.
    fn call_a_in<T: Send + 'static>(&self, name: &str, hands: &[Option<Duration>], stop_ends: bool, call: impl FnOnce(&Writer) -> Result<T, Error> + Send + 'static) -> Pending<T> {
        let (tx, rx) = mpsc::channel();
        let (a, manual, hands) = (self.a.clone(), self.manual.clone(), hands.to_vec());
        let h = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let _stop_ends = stop_ends.then(storage_engine::StopEnds::enter);
                let got = in_scopes(&hands, || call(&a));
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        Pending { rx, id: h.thread().id() }
    }

    /// True when the thread `id` waits on the clock within 5 s of real time
    /// (see `soon`).
    fn waits_on_clock(&self, id: ThreadId) -> bool {
        soon(|| self.spy.has_sliced(id))
    }
}

/// F gives `Busy(LIMIT)` at exactly the stall limit with no progress: the
/// clock moves in steps of 1 s from `start` to `start + LIMIT + 1 s`. F read
/// the clock at the limit, and the stall counts once on `busy.slot_wait`.
/// `sliced` is the result of the gate before the first step.
fn flush_stall(r: &Two, f: &Pending<()>, sliced: bool, start: Duration) {
    for _ in 0..(LIMIT + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = f.wait() else {
        panic!("no Busy at the stall limit: the flush wait has no limit");
    };
    assert!(sliced, "the flush did not wait on the clock before the clock moved");
    assert!(matches!(got, Err(Error::Busy(d)) if d == LIMIT), "the flush gave {got:?} at {at:?}; it must give Busy({LIMIT:?}) at the stall limit");
    assert_eq!(r.spy.first_read_from(f.id, start + LIMIT), Some(start + LIMIT), "the flush did not read the clock at the stall limit");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
}

/// Q3, row 2: the wait of `flush` for the packs sealed before the call. Two
/// helper threads hold both slots with the uploads of their own flushes, and
/// the open packs of writer A are empty. F makes no slot wait; with no
/// upload end it gives `Busy(LIMIT)` at exactly the stall limit. After the
/// holds end, each object reads back.
#[test]
fn flush_upload_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("flush_upload_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case1();
    r.seal_a(2);
    let waits = r.a.slot_waits();
    let f = r.flush_a();
    let sliced = r.waits_on_clock(f.id);
    let start = r.manual.now();
    flush_stall(&r, &f, sliced, start);
    assert_eq!(r.a.slot_waits(), waits, "the flush made a slot wait: the test must reach the wait for the sealed packs");
    r.reads_back(&[], 0);
}

/// Q3, a guard: the flush of row 2 waits while writer B ends an upload every
/// 59 s for 10 rounds (590 s). F gives no `Busy`; when the holds end, it
/// gives Ok, and each object reads back.
#[test]
fn flush_waits_through_ten_rounds_of_store_progress() {
    let _dog = watchdog("flush_waits_through_ten_rounds_of_store_progress", DOG);
    let mut r = Two::case1();
    r.seal_a(2);
    let f = r.flush_a();
    // The base waits off the clock: there is no slice to wait for.
    r.waits_on_clock(f.id);
    let start = r.manual.now();
    let script = r.rounds_b(start);
    for k in 1..=ROUNDS {
        r.manual.advance(ROUND);
        if let Some((got, at)) = f.now() {
            panic!("the flush gave {got:?} at {at:?} (round {k}) while writer B ended an upload every {ROUND:?}");
        }
    }
    script.join().expect("the rounds of writer B");
    r.gate.open();
    let Some((got, at)) = f.wait() else {
        panic!("the flush did not return after the held uploads ended");
    };
    got.unwrap_or_else(|e| panic!("the flush gave {e:?} at {at:?} while writer B ended an upload every {ROUND:?}"));
    assert!(at >= start + ROUND * ROUNDS, "the flush returned at {at:?}, before the last round");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "a busy source counted");
    r.reads_back(&[], 0);
}

/// Q3, row 1: the wait of `flush` for a slot of a pack of many objects. Both
/// slots hold uploads of the helper threads, and the open pack of writer A
/// has an object, so the flush must seal it and finds no slot. With no
/// upload end, F gives `Busy(LIMIT)` at exactly the stall limit, from its
/// slot wait.
#[test]
fn flush_slot_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("flush_slot_wait_ends_with_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let waits = r.a.slot_waits();
    let f = r.flush_a();
    until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() > waits);
    let sliced = r.waits_on_clock(f.id);
    let start = r.manual.now();
    flush_stall(&r, &f, sliced, start);
    assert!(r.a.slot_waits() > waits, "the flush made no slot wait: the test must reach the slot wait of flush");
    r.reads_back(&[], 0);
}

/// Plan 71-15, a guard of the 71-14 hypothesis (it holds today): each flush
/// wait counts its stall from its own first turn (its own snapshot of the
/// progress count and the clock), not from an older time. The store makes
/// no progress, and the clock moves two stall limits before the flush
/// starts. Then F waits: row 1 (`slot`, the slot wait of `flush`) or row 2
/// (the wait for the packs sealed before the call). F must give
/// `Busy(LIMIT)` exactly one stall limit after its own start, not at once.
fn a_flush_counts_its_stall_from_its_own_start(slot: bool) {
    let mut r = Two::case1();
    match slot {
        true => r.fill_a(),
        false => r.seal_a(2),
    }
    for _ in 0..(2 * LIMIT).as_secs() {
        r.manual.advance(STEP);
    }
    let waits = r.a.slot_waits();
    let f = r.flush_a();
    if slot {
        until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() > waits);
    }
    let sliced = r.waits_on_clock(f.id);
    let start = r.manual.now();
    flush_stall(&r, &f, sliced, start);
    r.reads_back(&[], 0);
}

/// See [`a_flush_counts_its_stall_from_its_own_start`]: row 1, the slot
/// wait of `flush`.
#[test]
fn a_flush_slot_wait_counts_its_stall_from_its_own_start() {
    let _dog = watchdog("a_flush_slot_wait_counts_its_stall_from_its_own_start", DOG);
    a_flush_counts_its_stall_from_its_own_start(true);
}

/// See [`a_flush_counts_its_stall_from_its_own_start`]: row 2, the wait for
/// the packs sealed before the call.
#[test]
fn a_flush_upload_wait_counts_its_stall_from_its_own_start() {
    let _dog = watchdog("a_flush_upload_wait_counts_its_stall_from_its_own_start", DOG);
    a_flush_counts_its_stall_from_its_own_start(false);
}

/// Q3: a lost lease ends a waiting flush with `LeaseLost` (before, the flush
/// waited again). F waits for a slot (row 1). Another writer takes branch
/// "a" by force, and the renewal of writer A finds the lost lease. The rig
/// is the one of the notify tests: with no notify the slice lasts an hour.
/// F ends within the event bound, with no move of the clock.
#[test]
fn flush_a_lost_lease_ends_the_waiting_flush() {
    let _dog = watchdog("flush_a_lost_lease_ends_the_waiting_flush", DOG);
    let mut r = notify_rig();
    r.fill_a();
    let f = r.flush_a();
    until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() >= 1);
    r.waits_on_clock(f.id);
    let t = r.manual.now();
    let other = take_a(&r);
    assert!(matches!(r.a.renew(), Err(Error::LeaseLost)));
    let Some((got, at)) = f.wait() else {
        panic!("the waiting flush did not end at the lost lease");
    };
    assert!(matches!(got, Err(Error::LeaseLost)), "the flush gave {got:?} at {at:?}");
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.gate.open();
    r.fillers_done();
    drop(other);
}

/// Q3, a guard: an upload end wakes the flush that waits for the pack that a
/// helper thread sealed (row 2), with no move of the clock. The rig is the
/// one of the notify tests, so only the notify of the upload end can end the
/// wait in time. F gives Ok, and the object reads back.
#[test]
fn flush_wakes_at_an_upload_end_with_no_clock_move() {
    let _dog = watchdog("flush_wakes_at_an_upload_end_with_no_clock_move", DOG);
    let mut r = notify_rig();
    r.seal_a(1);
    let f = r.flush_a();
    assert!(r.waits_on_clock(f.id), "the flush does not wait on the clock");
    let t = r.manual.now();
    r.gate.release_one();
    let Some((got, at)) = f.wait() else {
        panic!("the waiting flush did not end at the upload end");
    };
    got.unwrap_or_else(|e| panic!("the flush gave {e:?} at {at:?}"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.reads_back(&[], 0);
}

/// Q3, a guard: an upload failure wakes the flush that waits for the pack
/// (row 2). The flush takes the failed pack and uploads it again on its own
/// thread (no hold is armed then), with no move of the clock, and gives Ok.
/// The helper flush whose upload failed gives the error.
#[test]
fn flush_ends_at_an_upload_failure_and_uploads_the_pack_again() {
    let _dog = watchdog("flush_ends_at_an_upload_failure_and_uploads_the_pack_again", DOG);
    let mut r = notify_rig();
    r.seal_a(1);
    let f = r.flush_a();
    assert!(r.waits_on_clock(f.id), "the flush does not wait on the clock");
    let t = r.manual.now();
    let before = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    r.gate.fail_one();
    let Some((got, at)) = f.wait() else {
        panic!("the waiting flush did not end at the upload failure");
    };
    got.unwrap_or_else(|e| panic!("the flush gave {e:?} at {at:?}"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    let after = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    // The failed upload and the upload again of its pack.
    assert!(after >= before + 2, "progress went from {before} to {after}");
    r.reads_back(&[], 1);
}

/// #853 for the flush wait: each turn reads the progress count and the
/// clock as one snapshot. F waits for the packs that the helper threads
/// sealed (row 2). In the turn at its stall deadline, an upload of the store
/// ends between its read of the count and its read of the clock (the clock
/// of the test adds 1 to the count inside that `now()`). The change came
/// before the time that the turn reads, so F must wait on, and give
/// `Busy(LIMIT)` one stall limit after that change. With two plain reads the
/// turn pairs the old count with the new time: a false `Busy` at the first
/// deadline.
#[test]
fn flush_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock() {
    let _dog = watchdog("flush_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock", DOG);
    let mut r = Two::case1();
    r.seal_a(2);
    let f = r.flush_a();
    assert!(r.waits_on_clock(f.id), "the flush does not wait on the clock");
    let start = r.manual.now();
    r.spy.bump_at(f.id, start + LIMIT, r.s.progress.clone());
    r.manual.advance(LIMIT);
    assert!(r.spy.bumped(), "the upload end in the turn at the deadline did not come: the test did not run the case");
    // The turn at the deadline has read the clock. It returns (a false
    // `Busy`) or waits again (one more slice).
    let slices = r.spy.slices_of(f.id);
    let mut early = None;
    let waits_on = soon(|| {
        if early.is_none() {
            early = f.now();
        }
        early.is_some() || r.spy.slices_of(f.id) > slices
    });
    if let Some((got, at)) = early {
        panic!("the flush gave {got:?} at {at:?}: at its stall deadline it missed the upload end that came before the time it read");
    }
    assert!(waits_on, "the flush did not return and did not wait again after its stall deadline");
    for _ in 0..(LIMIT + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    let Some((got, at)) = f.wait() else {
        panic!("no Busy one stall limit after the upload end");
    };
    assert!(matches!(got, Err(Error::Busy(d)) if d == LIMIT), "the flush gave {got:?} at {at:?}; it must give Busy({LIMIT:?})");
    assert_eq!(r.spy.first_read_from(f.id, start + 2 * LIMIT), Some(start + 2 * LIMIT), "the flush did not read the clock one stall limit after the upload end");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
    r.reads_back(&[], 0);
}

// ── Plan 71-16 (review WR-01 of Phase 71): the slot reservation ─────────────

/// Runs `f` on a new thread in the owner scope of `res`, with the hand-back
/// `hand` (as the cut of a `root commit`: zero), and gives the result
/// within `EVENT` of real time (`None`: the call did not return).
fn as_owner<T: Send + 'static>(res: &Arc<SlotReservation>, hand: Option<Duration>, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    let res = Arc::clone(res);
    std::thread::Builder::new()
        .name("the owner".to_string())
        .spawn(move || {
            let got = {
                let _hand = HandBack::enter(hand);
                let _own = res.enter();
                f()
            };
            // The handle of this thread goes before the result: a drop of
            // the reservation by the test after the result is then the last
            // drop.
            drop(res);
            tx.send(got).ok();
        })
        .unwrap();
    // real time: watchdog: the bound of the result of the owner call on its own thread
    rx.recv_timeout(EVENT).ok()
}

/// Case 1 with both slots of writer A held, and a put of the owner of `res`
/// that hands back at once: it registers the reservation. Then one held
/// upload ends, so one slot is free.
fn reserved_with_one_free_slot(r: &mut Two, res: &Arc<SlotReservation>) {
    r.fill_a();
    let a = r.a.clone();
    let got = as_owner(res, Some(Duration::ZERO), move || a.put(&noise(500, OBJECT))).expect("the put of the owner returns at its hand-back");
    assert!(matches!(got, Err(Error::Busy(d)) if d == Duration::ZERO), "the put of the owner gave {got:?}: it must hand back at once");
    assert!(r.a.slot_reserved(false), "the hand-back of the owner did not register the reservation");
    release_one_freed(r);
}

/// One held upload of writer A ends, and its slot is free: the turnstile
/// says that the backend write ended, but the writer frees the slot (and
/// counts the event) after that, on the thread of the upload. So the call
/// waits for the event of writer A (a real-time event poll). Before, a try
/// right after `release_one` could still find the slot taken (#71-16, a
/// flake of res03 in the suites).
fn release_one_freed(r: &Two) {
    let events = r.a.slot_events();
    r.gate.release_one();
    until(&|| "the upload end of writer A did not free its slot".to_string(), || r.a.slot_events() > events);
}

/// The next free slot is kept for the owner: after one held upload ends, a
/// put that is not the owner finds no slot (`try_put`: `NoSlot`, nothing
/// changes), and a put of the owner gets the slot at once (no wait). The
/// release ends the reservation.
#[test]
fn res01_the_next_free_slot_goes_to_the_owner_of_the_reservation() {
    let _dog = watchdog("res01_the_next_free_slot_goes_to_the_owner_of_the_reservation", DOG);
    let mut r = Two::case1();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    let other = noise(501, OBJECT);
    assert_eq!(r.a.try_put(&other).unwrap(), Put::NoSlot { large: false }, "a put that is not the owner took the kept slot");
    let (a, mine) = (r.a.clone(), noise(502, OBJECT));
    let waits = r.a.slot_waits();
    let got = as_owner(&res, Some(Duration::ZERO), move || a.put(&mine)).expect("the put of the owner returns");
    assert!(got.is_ok(), "the put of the owner gave {got:?}: the kept slot is for it");
    assert_eq!(r.a.slot_waits(), waits, "the put of the owner waited for a slot");
    res.release();
    assert!(!r.a.slot_reserved(false), "the release did not end the reservation");
    r.reads_back(&[noise(502, OBJECT)], 0);
}

/// The drop of the reservation (every end of a retry) gives the kept slot
/// back: a put that waits for it wakes at once by the notify (the rig of
/// the notify tests: each slice lasts until a wake, up to one hour, and the
/// clock does not move), and stores. No slot leaks.
#[test]
fn res02_the_drop_of_a_reservation_wakes_a_waiting_put_and_gives_the_slot_back() {
    let _dog = watchdog("res02_the_drop_of_a_reservation_wakes_a_waiting_put_and_gives_the_slot_back", DOG);
    let mut r = notify_rig();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    let data = noise(503, OBJECT);
    let (waits, t0) = (r.a.slot_waits(), r.manual.now());
    let p = r.put_a(&data);
    until(&|| "the put does not wait for the kept slot".to_string(), || r.a.slot_waits() > waits && r.spy.has_sliced(p.id));
    assert!(p.now().is_none(), "the put that is not the owner did not wait for the kept slot");
    drop(res);
    let Some((got, at)) = p.wait() else {
        panic!("the put did not wake at the drop of the reservation: the kept slot leaked, or the drop did not wake it");
    };
    assert!(got.is_ok(), "the put gave {got:?} at {at:?}");
    assert_eq!(at, t0, "the clock moved: the put woke at a slice, not by the notify");
    assert!(!r.a.slot_reserved(false), "the drop did not end the reservation");
    r.reads_back(&[data], 0);
}

/// No writer starvation: with two slots, a reservation keeps one slot only.
/// When the held uploads end, a put that is not the owner stores at once
/// (it seals a pack into the other slot) while the reservation is in place.
#[test]
fn res03_with_two_slots_other_puts_still_store_while_a_reservation_waits() {
    let _dog = watchdog("res03_with_two_slots_other_puts_still_store_while_a_reservation_waits", DOG);
    let mut r = Two::case1();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    release_one_freed(&r);
    let data = noise(504, OBJECT);
    let progress = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    assert!(matches!(r.a.try_put(&data).unwrap(), Put::Stored(_)), "a put that is not the owner found no slot: the reservation keeps more than one slot");
    assert!(r.a.slot_reserved(false), "the reservation ended: the test did not run the case");
    r.a.flush().unwrap();
    assert!(r.s.progress.load(std::sync::atomic::Ordering::Acquire) > progress, "the put of the other writer uploaded no pack");
    drop(res);
    r.reads_back(&[data], 0);
}

/// The close of the front ends the reservation (its owner gets `Stopped`
/// as each other put does), with a wake of the slot waiters.
#[test]
fn res04_the_close_flag_ends_the_reservation() {
    let _dog = watchdog("res04_the_close_flag_ends_the_reservation", DOG);
    let mut r = Two::case1();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    let events = r.a.slot_events();
    r.a.set_closing(true);
    assert!(!r.a.slot_reserved(false), "the close did not end the reservation");
    assert!(r.a.slot_events() > events, "the close did not count an event");
    r.a.set_closing(false);
    drop(res);
    r.reads_back(&[], 0);
}

/// A flush of a thread that is not the owner does not take the kept slot:
/// it waits for a slot (one more slot wait) while the reservation is in
/// place. The flush of the owner takes it at once: with one slot, an owner
/// whose own sync could not use the kept slot would wait for itself.
#[test]
fn res05_a_flush_waits_for_the_kept_slot_unless_it_is_the_owner() {
    let _dog = watchdog("res05_a_flush_waits_for_the_kept_slot_unless_it_is_the_owner", DOG);
    let mut r = Two::case1();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    let waits = r.a.slot_waits();
    let f = r.flush_a();
    until(&|| "the flush that is not the owner does not wait for a slot".to_string(), || r.a.slot_waits() > waits);
    assert!(f.now().is_none(), "the flush that is not the owner returned");
    r.gate.open();
    let Some((got, _)) = f.wait() else { panic!("the flush did not return after the holds ended") };
    assert!(got.is_ok(), "the flush gave {got:?}");
    drop(res);

    // One slot: the owner flush uses the slot that its reservation keeps.
    let mut one = Two::new(Tuning { pack_objects: 1, seals_in_flight: 1, ..Tuning::default() });
    one.gate.hold_next(1);
    let filled: Vec<Vec<u8>> = (1..=2).map(|n| noise(600 + n, OBJECT)).collect();
    one.fillers.push(one.spawn_puts("held-1", filled.clone()));
    one.gate.wait_held(1);
    one.filled = filled;
    let res = Arc::new(SlotReservation::new());
    let a = one.a.clone();
    let got = as_owner(&res, Some(Duration::ZERO), move || a.put(&noise(610, OBJECT))).expect("the put of the owner returns");
    assert!(matches!(got, Err(Error::Busy(_))), "the put of the owner gave {got:?}");
    assert!(one.a.slot_reserved(false), "no reservation: the test did not run the case");
    release_one_freed(&one);
    let (a, waits) = (one.a.clone(), one.a.slot_waits());
    let got = as_owner(&res, None, move || a.flush()).expect("the flush of the owner did not return: it waited for its own reservation");
    assert!(got.is_ok(), "the flush of the owner gave {got:?}");
    assert_eq!(one.a.slot_waits(), waits, "the flush of the owner waited for a slot");
    drop(res);
    one.reads_back(&[], 0);
}

/// One reservation of a kind for each writer: a second owner whose put
/// hands back does not register. It is not the owner of the kept slot, so
/// it finds no slot; after the drop of the first reservation its next
/// hand-back registers its own.
#[test]
fn res06_a_second_owner_does_not_register_and_does_not_get_the_kept_slot() {
    let _dog = watchdog("res06_a_second_owner_does_not_register_and_does_not_get_the_kept_slot", DOG);
    let mut r = Two::case1();
    let first = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &first);
    let second = Arc::new(SlotReservation::new());
    let a = r.a.clone();
    let got = as_owner(&second, Some(Duration::ZERO), move || a.put(&noise(700, OBJECT))).expect("the put of the second owner returns");
    assert!(matches!(got, Err(Error::Busy(_))), "the second owner got {got:?}: the kept slot is for the first owner");
    let (a, mine) = (r.a.clone(), noise(701, OBJECT));
    let got = as_owner(&first, Some(Duration::ZERO), move || a.put(&mine)).expect("the put of the first owner returns");
    assert!(got.is_ok(), "the first owner gave {got:?}: the hand-back of the second owner took its reservation");
    drop(first);
    assert!(!r.a.slot_reserved(false), "the drop of the first reservation did not end it");
    r.gate.release_one();
    // Both slots are free: fill one, then the hand-back of the second owner
    // on a full writer registers its own reservation.
    r.gate.hold_next(2);
    let held: Vec<Vec<u8>> = (1..=2).map(|n| noise(710 + n, OBJECT)).collect();
    r.fillers.push(r.spawn_puts("held-3", held.clone()));
    r.gate.wait_held(1);
    r.fillers.push(r.spawn_puts("held-4", vec![noise(713, OBJECT)]));
    r.gate.wait_held(2);
    let a = r.a.clone();
    let got = as_owner(&second, Some(Duration::ZERO), move || a.put(&noise(714, OBJECT))).expect("the put of the second owner returns");
    assert!(matches!(got, Err(Error::Busy(_))), "the put of the second owner gave {got:?}");
    assert!(r.a.slot_reserved(false), "the second owner did not register after the first one ended");
    drop(second);
    r.filled.extend(held);
    r.filled.push(noise(713, OBJECT));
    r.reads_back(&[noise(701, OBJECT)], 0);
}

/// One writer for each reservation: a reservation that writer A keeps does
/// not register in writer B when a put of the owner on B hands back.
#[test]
fn res07_a_reservation_kept_by_one_writer_does_not_register_in_another() {
    let _dog = watchdog("res07_a_reservation_kept_by_one_writer_does_not_register_in_another", DOG);
    let mut r = Two::case1();
    let res = Arc::new(SlotReservation::new());
    reserved_with_one_free_slot(&mut r, &res);
    // Fill both slots of writer B with held uploads (one upload of writer A
    // is still held).
    r.gate.hold_next(2);
    let mut fill_b = Vec::new();
    for (k, data) in [vec![noise(801, OBJECT), noise(802, OBJECT)], vec![noise(803, OBJECT)]].into_iter().enumerate() {
        let b = r.b.clone();
        fill_b.push(std::thread::Builder::new().name(format!("b-held-{k}")).spawn(move || data.iter().map(|d| b.put(d)).collect::<Vec<_>>()).unwrap());
        r.gate.wait_held(k + 2);
    }
    r.gate.wait_held(3);
    let b = r.b.clone();
    let got = as_owner(&res, Some(Duration::ZERO), move || b.put(&noise(804, OBJECT))).expect("the put of the owner on writer B returns");
    assert!(matches!(got, Err(Error::Busy(_))), "the put of the owner on writer B gave {got:?}");
    assert!(r.a.slot_reserved(false), "writer A lost the reservation");
    assert!(!r.b.slot_reserved(false), "writer B registered a reservation that writer A keeps");
    drop(res);
    r.gate.open();
    for h in fill_b {
        assert!(h.join().unwrap().iter().all(Result::is_ok), "a put of writer B failed");
    }
    r.reads_back(&[], 0);
}

/// The kind of the reservation comes from the put that handed back: a large
/// put (case 2: the large slots, held by the upload threads) registers a
/// reservation of the large slots only. When a large upload ends, the
/// owner gets the freed large slot.
#[test]
fn res08_a_large_put_of_the_owner_reserves_a_large_slot() {
    let _dog = watchdog("res08_a_large_put_of_the_owner_reserves_a_large_slot", DOG);
    let mut r = Two::case2();
    r.fill_large();
    let res = Arc::new(SlotReservation::new());
    let a = r.a.clone();
    let got = as_owner(&res, Some(Duration::ZERO), move || a.put(&noise(900, LARGE))).expect("the large put of the owner returns");
    assert!(matches!(got, Err(Error::Busy(d)) if d == Duration::ZERO), "the large put of the owner gave {got:?}");
    assert!(r.a.slot_reserved(true), "no reservation of the large slots");
    assert!(!r.a.slot_reserved(false), "a large put reserved a slot of the packs of many objects");
    r.gate.release_one();
    // The owner waits (no hand-back) until the upload thread frees its
    // large slot: the event wakes it, and the clock does not move.
    let (a, mine) = (r.a.clone(), noise(902, LARGE));
    let got = as_owner(&res, None, move || a.put(&mine)).expect("the large put of the owner did not get the freed large slot");
    assert!(got.is_ok(), "the large put of the owner gave {got:?}: the kept large slot is for it");
    drop(res);
    r.reads_back(&[noise(902, LARGE)], 0);
}

// ── Plan 71-18: a later wait after a give-up of the store ends at once ──────

impl Two {
    /// Runs `call` on writer A on its own thread named `name`.
    fn call_a<T: Send + 'static>(&self, name: &str, call: impl FnOnce(&Writer) -> Result<T, Error> + Send + 'static) -> Pending<T> {
        let (tx, rx) = mpsc::channel();
        let (a, manual) = (self.a.clone(), self.manual.clone());
        let h = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let got = call(&a);
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        Pending { rx, id: h.thread().id() }
    }

    /// The result of `p`, which must end with no wait on the clock: it fails
    /// the test as soon as `p` waits in a slice of the clock (it does not end
    /// at once), or when no result comes within `EVENT` of real time.
    fn at_once<T>(&self, p: &Pending<T>, what: &str) -> Got<T> {
        let start = Instant::now();
        loop {
            if let Some(got) = p.now() {
                return got;
            }
            assert!(!self.spy.has_sliced(p.id), "{what} waits on the clock: it does not end at once");
            // real time: event-wait: the bound of the result of the call on its own thread
            assert!(start.elapsed() < EVENT, "{what} gave no result");
            std::thread::yield_now();
        }
    }

    /// Waits (real time) until `p` waits on the clock.
    fn on_clock<T>(&self, p: &Pending<T>, what: &str) {
        until(&|| format!("{what} does not wait on the clock"), || self.spy.has_sliced(p.id));
    }

    /// Writer B puts one object and flushes: its pack passes the turnstile
    /// (no hold is armed), so `Store::progress` moves.
    fn end_one_upload_of_b(&self, n: u64) {
        let before = self.s.progress.load(std::sync::atomic::Ordering::Acquire);
        self.b.put(&noise(n, OBJECT)).unwrap();
        self.b.flush().unwrap();
        assert!(self.s.progress.load(std::sync::atomic::Ordering::Acquire) > before, "writer B ended no upload");
    }
}

/// The busy result of a stall: `Busy(LIMIT)`.
fn stalled<T: std::fmt::Debug>(got: &Result<T, Error>) -> bool {
    matches!(got, Err(Error::Busy(d)) if *d == LIMIT)
}

/// Plan 71-18 (owner decision): a put P of writer A gives up at the stall
/// limit with no store progress. Then a new put and a flush of writer A end
/// with `Busy(slot_stall)` at once, with no move of the clock: the store
/// made no progress since the give-up. Each at-once end counts once on
/// `busy.slot_wait` and is no hand-back. After one upload end of writer B (on
/// the same store), a new put waits the whole stall limit again.
#[test]
fn gu01_after_a_give_up_a_new_put_and_a_flush_end_at_once_until_an_upload_ends() {
    let _dog = watchdog("gu01_after_a_give_up_a_new_put_and_a_flush_end_at_once_until_an_upload_ends", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let p = r.put_a(&noise(60, OBJECT));
    r.wait_turn(&p, true);
    let start = r.manual.now();
    r.manual.advance(LIMIT - STEP);
    assert!(p.now().is_none(), "P ended before the stall limit");
    r.manual.advance(STEP);
    let (got, at) = p.wait().expect("P did not end at the stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "P gave {got:?} at {at:?}");
    let gave_up = r.manual.now();

    let (got, at) = r.at_once(&r.put_a(&noise(61, OBJECT)), "a put after the give-up");
    assert!(stalled(&got), "a put after the give-up gave {got:?}");
    assert_eq!(at, gave_up, "a put after the give-up ended at {at:?}, not at once");
    let (got, at) = r.at_once(&r.call_a("flush", |a| a.flush()), "a flush after the give-up");
    assert!(stalled(&got), "a flush after the give-up gave {got:?}");
    assert_eq!(at, gave_up, "a flush after the give-up ended at {at:?}, not at once");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 3, ..BusySnapshot::default() }, "each busy end counts once on slot_wait");
    assert_eq!(r.a.slot_yields(), 0, "an at-once end is no hand-back");

    // One upload end of the store: a new wait gets the whole stall limit.
    r.end_one_upload_of_b(62);
    let p3 = r.put_a(&noise(63, OBJECT));
    r.on_clock(&p3, "a put after the upload end");
    let start3 = r.manual.now();
    r.manual.advance(LIMIT - STEP);
    if let Some((got, at)) = p3.now() {
        panic!("a put after the upload end gave {got:?} at {at:?}, before its own stall limit");
    }
    r.manual.advance(STEP);
    let (got, at) = p3.wait().expect("the put after the upload end did not end at its stall limit");
    assert!(stalled(&got) && at == start3 + LIMIT, "the put after the upload end gave {got:?} at {at:?}");
    r.reads_back(&[], 0);
}

/// Plan 71-18: a wait that started before the give-up of another wait keeps
/// its own stall limit from its own start (the rule of 71-03 for it). P1
/// waits from 0 s, P2 from 3 s; P1 gives up at 60 s, P2 runs a turn right
/// after that, and gives up at 63 s.
#[test]
fn gu02_a_wait_that_started_before_the_give_up_keeps_its_own_stall() {
    let _dog = watchdog("gu02_a_wait_that_started_before_the_give_up_keeps_its_own_stall", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let p1 = r.put_a(&noise(70, OBJECT));
    r.wait_turn(&p1, true);
    let start = r.manual.now();
    r.manual.advance(Duration::from_secs(3));
    let p2 = r.put_a(&noise(71, OBJECT));
    r.on_clock(&p2, "P2");
    r.manual.advance(LIMIT - Duration::from_secs(3));
    let (got, at) = p1.wait().expect("P1 did not end at its stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "P1 gave {got:?} at {at:?}");
    // A slot event with no progress (the close flag is set to off again):
    // P2 runs a turn after the give-up, and it keeps its own stall there.
    let turns = r.spy.slices_of(p2.id);
    r.a.set_closing(false);
    until(&|| "P2 ran no turn after the slot event".to_string(), || r.spy.slices_of(p2.id) > turns || p2.now().is_some());
    r.manual.advance(Duration::from_secs(2));
    if let Some((got, at)) = p2.now() {
        panic!("P2 gave {got:?} at {at:?}, before its own stall limit (it started before the give-up)");
    }
    r.manual.advance(STEP);
    let (got, at) = p2.wait().expect("P2 did not end at its stall limit");
    assert!(stalled(&got) && at == start + Duration::from_secs(3) + LIMIT, "P2 gave {got:?} at {at:?}");
    r.reads_back(&[], 0);
}

/// Plan 71-18: the hand-back of a caller with a park is no give-up of the
/// store (it comes on a store that makes progress too). After P hands back
/// at 5 s, a put with no hand-back waits its whole stall limit.
#[test]
fn gu03_a_hand_back_is_no_give_up() {
    let _dog = watchdog("gu03_a_hand_back_is_no_give_up", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let five = Duration::from_secs(5);
    let p = r.put_a_in(&noise(80, OBJECT), &[Some(five)]);
    r.wait_turn(&p, true);
    r.manual.advance(five);
    let (got, _) = p.wait().expect("P did not hand back");
    assert!(matches!(got, Err(Error::Busy(d)) if d == five), "P gave {got:?}");
    let p2 = r.put_a(&noise(81, OBJECT));
    r.on_clock(&p2, "a put after the hand-back");
    let start = r.manual.now();
    r.manual.advance(LIMIT - STEP);
    if let Some((got, at)) = p2.now() {
        panic!("a put after a hand-back gave {got:?} at {at:?}, before its stall limit");
    }
    r.manual.advance(STEP);
    let (got, at) = p2.wait().expect("the put did not end at its stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "the put gave {got:?} at {at:?}");
    r.reads_back(&[], 0);
}

/// Plan 71-18: a wait that starts in the state still uploads again a pack of
/// its writer whose upload failed: that upload is progress. Writer A has a
/// failed pack in a slot; writer B (on the same store) gives up at its
/// stall limit; then a put of writer A takes the failed pack, uploads it and
/// stores its own object, with no move of the clock.
#[test]
fn gu04_a_wait_in_the_state_still_uploads_a_failed_pack_again() {
    let _dog = watchdog("gu04_a_wait_in_the_state_still_uploads_a_failed_pack_again", DOG);
    let mut r = Two::case1();
    r.fill_a();
    // The #851 rule: the failed pack is in a slot when the engine counted
    // its end (in the same hold it marks the pack for an upload again), not
    // when its write ended in the backend.
    let before = r.s.progress.load(std::sync::atomic::Ordering::Acquire);
    r.gate.fail_one();
    until(&|| "the engine did not count the failed upload".to_string(), || r.s.progress.load(std::sync::atomic::Ordering::Acquire) > before);
    // Both slots of writer B wait in held uploads, as `fill_a` does it for A.
    r.gate.hold_next(2);
    let spawn_b = |name: &str, data: Vec<Vec<u8>>| {
        let b = r.b.clone();
        std::thread::Builder::new().name(name.to_string()).spawn(move || data.iter().map(|d| b.put(d)).collect::<Vec<_>>()).unwrap()
    };
    let b_data: Vec<Vec<u8>> = (91..=93).map(|n| noise(n, OBJECT)).collect();
    let b1 = spawn_b("held-b1", b_data[..2].to_vec());
    r.gate.wait_held(2);
    let b2 = spawn_b("held-b2", b_data[2..].to_vec());
    r.gate.wait_held(3);
    let (tx, rx) = mpsc::channel();
    let (b, manual) = (r.b.clone(), r.manual.clone());
    let pb = std::thread::Builder::new()
        .name("pb".to_string())
        .spawn(move || {
            let got = b.put(&noise(94, OBJECT));
            tx.send((got, manual.now())).ok();
        })
        .unwrap();
    let pb = Pending { rx, id: pb.thread().id() };
    r.on_clock(&pb, "the put of writer B");
    let start = r.manual.now();
    r.manual.advance(LIMIT);
    let (got, at) = pb.wait().expect("the put of writer B did not end at its stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "the put of writer B gave {got:?} at {at:?}");

    let data = noise(95, OBJECT);
    let put = data.clone();
    let (got, at) = r.at_once(&r.call_a("p", move |a| a.put(&put)), "the put of writer A");
    let id = got.unwrap_or_else(|e| panic!("the put of writer A gave {e:?} at {at:?}: it did not upload the failed pack again"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.gate.open();
    for h in [b1, b2] {
        for got in h.join().unwrap() {
            got.unwrap();
        }
    }
    r.reads_back(&[data], 1);
}

/// Plan 71-18: a flush wait that gives up at its stall limit is a give-up of
/// the store too. Writer A has two sealed packs in held uploads; a flush
/// gives up at the stall limit; then a second flush and a put of writer A
/// end busy at once.
#[test]
fn gu05_a_flush_that_gives_up_is_a_give_up_too() {
    let _dog = watchdog("gu05_a_flush_that_gives_up_is_a_give_up_too", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let f = r.call_a("f1", |a| a.flush());
    r.on_clock(&f, "the first flush");
    let start = r.manual.now();
    r.manual.advance(LIMIT - STEP);
    assert!(f.now().is_none(), "the first flush ended before the stall limit");
    r.manual.advance(STEP);
    let (got, at) = f.wait().expect("the first flush did not end at the stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "the first flush gave {got:?} at {at:?}");
    let (got, at) = r.at_once(&r.call_a("f2", |a| a.flush()), "a flush after the give-up of a flush");
    assert!(stalled(&got) && at == start + LIMIT, "a flush after the give-up of a flush gave {got:?} at {at:?}");
    let (got, at) = r.at_once(&r.put_a(&noise(100, OBJECT)), "a put after the give-up of a flush");
    assert!(stalled(&got) && at == start + LIMIT, "a put after the give-up of a flush gave {got:?} at {at:?}");
    r.reads_back(&[], 0);
}

/// Plan 71-18: in a scope of `OwnStall` (the final commit of an unmount) a
/// wait that starts after a give-up with no progress since still waits its
/// own stall limit; outside the scope the same wait ends at once.
#[test]
fn gu06_a_wait_in_an_own_stall_scope_waits_its_own_limit_after_a_give_up() {
    let _dog = watchdog("gu06_a_wait_in_an_own_stall_scope_waits_its_own_limit_after_a_give_up", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let p = r.put_a(&noise(110, OBJECT));
    r.wait_turn(&p, true);
    r.manual.advance(LIMIT);
    let (got, _) = p.wait().expect("P did not end at the stall limit");
    assert!(stalled(&got), "P gave {got:?}");
    let data = noise(111, OBJECT);
    let own = r.call_a("own", move |a| {
        let _own = storage_engine::OwnStall::enter();
        a.put(&data)
    });
    r.on_clock(&own, "the put in the scope");
    let start = r.manual.now();
    r.manual.advance(LIMIT - STEP);
    if let Some((got, at)) = own.now() {
        panic!("the put in an own-stall scope gave {got:?} at {at:?}, before its own stall limit");
    }
    r.manual.advance(STEP);
    let (got, at) = own.wait().expect("the put in the scope did not end at its stall limit");
    assert!(stalled(&got) && at == start + LIMIT, "the put in the scope gave {got:?} at {at:?}");
    let (got, _) = r.at_once(&r.put_a(&noise(112, OBJECT)), "a put out of the scope");
    assert!(stalled(&got), "a put out of the scope gave {got:?}");
    r.reads_back(&[], 0);
}

/// Plan 71-18: a write that returned is progress of the store, also before
/// the engine counts the end of its upload (the gap of #851). P gives up at
/// the stall limit. Then the two held uploads of writer A end their writes
/// and stop in that gap (a test hook). A new put of writer A must not end
/// busy at once: the store made progress since the give-up. It waits, and
/// it stores its object when the uploads are counted.
#[test]
fn gu07_a_write_that_returned_after_a_give_up_ends_the_state_before_its_count() {
    let _dog = watchdog("gu07_a_write_that_returned_after_a_give_up_ends_the_state_before_its_count", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let p = r.put_a(&noise(120, OBJECT));
    r.wait_turn(&p, true);
    r.manual.advance(LIMIT);
    let (got, _) = p.wait().expect("P did not end at the stall limit");
    assert!(stalled(&got), "P gave {got:?}");
    // (writes in the gap, go on)
    let gap = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
    let hook_gap = Arc::clone(&gap);
    r.a.test_after_write(Some(Arc::new(move || {
        let (m, cv) = &*hook_gap;
        let mut g = m.lock().unwrap();
        g.0 += 1;
        cv.notify_all();
        // real time: watchdog: a write waits in the gap until the test lets it go; bounded so a failed test does not hang
        let _ = cv.wait_timeout_while(g, EVENT, |g| !g.1).unwrap();
    })));
    r.gate.open();
    until(&|| "the two held uploads did not reach the gap".to_string(), || gap.0.lock().unwrap().0 >= 2);
    let data = noise(121, OBJECT);
    let p2 = r.put_a(&data);
    let t = Instant::now();
    while !r.spy.has_sliced(p2.id) {
        if let Some((got, at)) = p2.now() {
            panic!("a put after the writes returned ended at once with {got:?} at {at:?}: the store made progress since the give-up");
        }
        // real time: event-wait: the put starts its wait on the clock
        assert!(t.elapsed() < EVENT, "the put neither waited nor ended");
        std::thread::yield_now();
    }
    {
        let (m, cv) = &*gap;
        m.lock().unwrap().1 = true;
        cv.notify_all();
    }
    let (got, at) = p2.wait().expect("the put did not end after the uploads were counted");
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?} after the uploads were counted"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.a.test_after_write(None);
    r.reads_back(&[data], 0);
}

/// Plan 71-18: a write that returned is progress of the store for the
/// stall of a wait too, before its end is counted (the gap of #851). P
/// waits from 0 s. At 59 s one held upload of writer A ends its write and
/// stops in the gap (a test hook). At 60 s P must not give up: the store
/// made progress at 59 s. When the upload is counted, P stores its object.
#[test]
fn gu08_a_write_that_returned_before_the_stall_limit_is_progress_before_its_count() {
    let _dog = watchdog("gu08_a_write_that_returned_before_the_stall_limit_is_progress_before_its_count", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(130, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    let gap = Arc::new((Mutex::new((0usize, false)), Condvar::new()));
    let hook_gap = Arc::clone(&gap);
    r.a.test_after_write(Some(Arc::new(move || {
        let (m, cv) = &*hook_gap;
        let mut g = m.lock().unwrap();
        g.0 += 1;
        cv.notify_all();
        // real time: watchdog: a write waits in the gap until the test lets it go; bounded so a failed test does not hang
        let _ = cv.wait_timeout_while(g, EVENT, |g| !g.1).unwrap();
    })));
    r.manual.advance(LIMIT - STEP);
    r.gate.release_one();
    until(&|| "the released upload did not reach the gap".to_string(), || gap.0.lock().unwrap().0 >= 1);
    r.manual.advance(STEP);
    // P runs its turn at 60 s and must go on waiting.
    let turns = r.spy.slices_of(p.id);
    until(&|| "P ran no turn at the stall limit".to_string(), || r.spy.slices_of(p.id) > turns || p.now().is_some());
    if let Some((got, at)) = p.now() {
        panic!("P gave {got:?} at {at:?}: a write returned at 59 s, so the store made progress");
    }
    {
        let (m, cv) = &*gap;
        m.lock().unwrap().1 = true;
        cv.notify_all();
    }
    let (got, at) = p.wait().expect("P did not end after the upload was counted");
    let id = got.unwrap_or_else(|e| panic!("P gave {e:?} at {at:?} after the upload was counted"));
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.a.test_after_write(None);
    r.reads_back(&[data], 0);
}

// ── Phase 73.1: the waits of `flush` after a stop ────────────────────────────

/// Waits until F waits for a slot of writer A on the clock, so the clock does
/// not move before F reads its start.
fn flush_waits(r: &Two, f: &Pending<()>) {
    until(&|| "the flush does not wait for a slot".to_string(), || r.a.slot_waits() >= 1);
    r.on_clock(f, "the flush");
}

/// D-03: in a scope of the stop rule ([`storage_engine::StopEnds`]), a stop
/// of the store ends the wait of a flush for a slot at its next turn, with no
/// move of the clock: the flush gives `Stopped`, as a put does in
/// `eng01_a_stop_ends_the_slot_wait_in_a_scope_of_the_stop_rule`. The stop
/// exit counts no `slot_wait` and no hand-back and marks no give-up: a new
/// flush right after waits on the clock (it is not stalled at once).
#[test]
fn stop731_a_flush_in_a_scope_of_the_stop_rule_ends_at_the_stop() {
    let _dog = watchdog("stop731_a_flush_in_a_scope_of_the_stop_rule_ends_at_the_stop", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let f = r.flush_a_stop_ends();
    flush_waits(&r, &f);
    let t = r.manual.now();
    if let Some((got, at)) = f.now() {
        panic!("the flush gave {got:?} at {at:?} before the stop");
    }
    let (busy, yields) = (r.s.busy.snapshot().slot_wait, r.a.slot_yields());
    r.s.stop.stop_own();
    let Some((got, at)) = f.wait() else {
        panic!("the flush in the scope of the stop rule did not end at the stop");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the flush gave {got:?}: the stop must end it with Stopped");
    assert_eq!(at, t, "the clock moved before the flush ended");
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.s.busy.snapshot().slot_wait, busy, "the stop exit counted a slot_wait");
    assert_eq!(r.a.slot_yields(), yields, "the stop exit counted a hand-back");
    assert!(!r.s.in_give_up_at(r.s.activity()), "the stop exit marked a give-up");
    let f2 = r.flush_a();
    r.on_clock(&f2, "a flush after the stop exit");
    if let Some((got, at)) = f2.now() {
        panic!("a flush after the stop exit gave {got:?} at {at:?}: it must wait for its own stall limit");
    }
    r.gate.open();
    let Some((got, at)) = f2.wait() else {
        panic!("the flush after the stop exit did not return after the held uploads ended");
    };
    assert!(got.is_ok(), "the flush after the stop exit gave {got:?} at {at:?}");
    r.reads_back(&[], 0);
}

/// D-03 and D-01: after the stop, the stop rule comes before the hand-back.
/// On a thread in a scope of the stop rule and in a hand-back scope of 0 s,
/// with the stop flag set before the call, a put and a flush each give
/// `Stopped` at their first wait turn, not `Busy(0 s)`. No busy source and
/// no hand-back counts.
#[test]
fn stop731_the_stop_rule_wins_over_the_hand_back_after_the_stop() {
    let _dog = watchdog("stop731_the_stop_rule_wins_over_the_hand_back_after_the_stop", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.s.stop.stop_own();
    let t = r.manual.now();
    let data = noise(730, OBJECT);
    let p = r.call_a_in("p", &[Some(Duration::ZERO)], true, move |a| a.put(&data));
    let Some((got, at)) = p.wait() else {
        panic!("the put in the scope of the stop rule did not end at its first turn");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the put gave {got:?} at {at:?}: the stop rule must win over the hand-back");
    let f = r.flush_a_in(&[Some(Duration::ZERO)], true);
    let Some((got, at)) = f.wait() else {
        panic!("the flush in the scope of the stop rule did not end at its first turn");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the flush gave {got:?} at {at:?}: the stop rule must win over the hand-back");
    assert_eq!(at, t, "the clock moved");
    assert_eq!(r.a.slot_yields(), 0, "a stop exit counted a hand-back");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "a stop exit counted a busy source");
    r.reads_back(&[], 0);
}

/// D-02 (the default of D-04 of Phase 70 stays): with no scope of the stop
/// rule, a flush does not read the stop flag. With the flag set, the flush
/// waits for a slot past several clock steps below the stall limit; it ends
/// with Ok only when the held uploads end. No busy source counts.
#[test]
fn stop731_a_flush_out_of_the_stop_rule_keeps_waiting_at_the_stop() {
    let _dog = watchdog("stop731_a_flush_out_of_the_stop_rule_keeps_waiting_at_the_stop", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.s.stop.stop_own();
    let f = r.flush_a();
    flush_waits(&r, &f);
    let start = r.manual.now();
    let past = start + STEP * 10;
    for _ in 0..10 {
        r.manual.advance(STEP);
    }
    until(&|| format!("the flush did not read the clock at {past:?}"), || r.spy.first_read_from(f.id, past).is_some());
    if let Some((got, at)) = f.now() {
        panic!("the flush gave {got:?} at {at:?}: with no scope the stop flag must not end the flush");
    }
    r.gate.open();
    let Some((got, at)) = f.wait() else {
        panic!("the flush did not return after the held uploads ended");
    };
    assert!(got.is_ok(), "the flush gave {got:?} at {at:?}: with no scope the stop flag must not end the flush");
    assert_eq!(r.a.slot_yields(), 0, "a flush with no hand-back counted on slot_yields");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "a busy source counted");
    r.reads_back(&[], 0);
}

/// D-01 (engine part): after the stop, a flush reads the hand-back of its
/// thread, as a put does. The stop flag is set before the call, the thread of
/// F is in a hand-back scope of 5 s (no scope of the stop rule), and no
/// upload ends. F still waits one step before the hand-back, and gives
/// `Busy(5 s)` at exactly 5 s after its first wait turn. The hand-back counts
/// once on `busy.slot_wait` and once on `slot_yields`, and it is no give-up
/// of the store (as `gu03_a_hand_back_is_no_give_up` checks for a put).
#[test]
fn stop731_a_flush_after_the_stop_hands_back_at_the_bound() {
    let _dog = watchdog("stop731_a_flush_after_the_stop_hands_back_at_the_bound", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.s.stop.stop_own();
    let f = r.flush_a_in(&[Some(HAND_BACK)], false);
    flush_waits(&r, &f);
    let start = r.manual.now();
    let before = start + HAND_BACK - STEP;
    r.manual.advance(HAND_BACK - STEP);
    until(&|| format!("the flush did not read the clock at {before:?}"), || r.spy.first_read_from(f.id, before).is_some());
    if let Some((got, at)) = f.now() {
        panic!("the flush gave {got:?} at {at:?}, before its hand-back of {HAND_BACK:?}");
    }
    r.manual.advance(STEP);
    let Some((got, at)) = f.wait() else {
        panic!("the flush did not hand back at {HAND_BACK:?} after the stop");
    };
    assert!(
        matches!(got, Err(Error::Busy(d)) if d == HAND_BACK),
        "the flush gave {got:?} at {at:?}; after the stop it must give Busy({HAND_BACK:?}) at the hand-back"
    );
    assert_eq!(at, start + HAND_BACK, "the flush did not end at the hand-back");
    assert_eq!(r.spy.first_read_from(f.id, start + HAND_BACK), Some(start + HAND_BACK), "the flush did not read the clock at the hand-back");
    assert_eq!(r.a.slot_yields(), 1, "the hand-back did not count on slot_yields");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
    assert!(!r.s.in_give_up_at(r.s.activity()), "the hand-back of a flush marked a give-up");
    r.reads_back(&[], 0);
}

/// D-01: before the stop, a flush does not read the hand-back of its thread
/// (only a put of a caller with a park hands back then, so the park path does
/// not change). In a hand-back scope of 5 s with no stop flag, F waits past
/// 5 s (it reads the clock at 6 s and has not returned), and gives Ok when the
/// held uploads end. No hand-back counts.
#[test]
fn stop731_a_flush_in_a_hand_back_scope_does_not_hand_back_before_the_stop() {
    let _dog = watchdog("stop731_a_flush_in_a_hand_back_scope_does_not_hand_back_before_the_stop", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let f = r.flush_a_in(&[Some(HAND_BACK)], false);
    flush_waits(&r, &f);
    let start = r.manual.now();
    let past = start + HAND_BACK + STEP;
    for _ in 0..(HAND_BACK + STEP).as_secs() {
        r.manual.advance(STEP);
    }
    until(&|| format!("the flush did not read the clock at {past:?}"), || r.spy.first_read_from(f.id, past).is_some());
    if let Some((got, at)) = f.now() {
        panic!("the flush gave {got:?} at {at:?}: before the stop a flush must not read the hand-back");
    }
    r.gate.open();
    let Some((got, at)) = f.wait() else {
        panic!("the flush did not return after the held uploads ended");
    };
    assert!(got.is_ok(), "the flush gave {got:?} at {at:?} with no stop flag");
    assert_eq!(r.a.slot_yields(), 0, "a flush before the stop counted a hand-back");
    assert_eq!(r.s.busy.snapshot(), BusySnapshot::default(), "a busy source counted");
    r.reads_back(&[], 0);
}

/// D-04 (engine part): after the stop, the stall and a hand-back of the same
/// length end at the same turn of a flush; the stall is checked first, so the
/// tie goes to the stall, as for a put
/// (`eng01_a_tie_of_the_stall_and_the_hand_back_goes_to_the_stall`). F gives
/// `Busy(LIMIT)` at exactly the limit, the give-up is marked, and no
/// hand-back counts.
#[test]
fn stop731_a_tie_of_the_stall_and_the_hand_back_of_a_flush_goes_to_the_stall() {
    let _dog = watchdog("stop731_a_tie_of_the_stall_and_the_hand_back_of_a_flush_goes_to_the_stall", DOG);
    let mut r = Two::case1();
    r.fill_a();
    r.s.stop.stop_own();
    let f = r.flush_a_in(&[Some(LIMIT)], false);
    flush_waits(&r, &f);
    let start = r.manual.now();
    flush_stall(&r, &f, true, start);
    assert_eq!(r.a.slot_yields(), 0, "the tie went to the hand-back");
    assert!(r.s.in_give_up_at(r.s.activity()), "the stall exit of the tie marked no give-up");
    r.reads_back(&[], 0);
}

/// D-08 of Phase 73.1: two stores of one store process share the process
/// part of the stop flag, and each has its own part (`StopFlag::for_store`,
/// as the opener of an `App` gives each store it opens). Store B (the store
/// of writer A of the rig) has both slots held, and a put of writer A waits
/// for a slot in a scope of the stop rule. The own stop of store A (the end
/// of another mount) does not end that wait: the put still waits after clock
/// steps below the stall. The process part (the first signal) then ends it
/// with `Stopped` at its next turn, with no move of the clock.
#[test]
fn stop731_a_stop_of_one_store_leaves_the_stop_rule_wait_of_another_store() {
    let _dog = watchdog("stop731_a_stop_of_one_store_leaves_the_stop_rule_wait_of_another_store", DOG);
    let mut r = Two::case1();
    let mut store_a = r.s.clone();
    store_a.stop = r.s.stop.for_store();
    r.fill_a();
    let data = noise(731, OBJECT);
    let p = r.put_a_stop_ends(&data);
    r.wait_turn(&p, true);
    store_a.stop.stop_own();
    assert!(store_a.stop.is_set() && !r.s.stop.is_set(), "the own stop of store A must not set the flag of store B");
    let start = r.manual.now();
    let steps = 3u32;
    for _ in 0..steps {
        r.manual.advance(STEP);
    }
    let past = start + STEP * steps;
    assert!(past - start < r.s.t.slot_stall, "the steps stay below the stall");
    until(&|| format!("the put did not read the clock at {past:?}"), || r.spy.first_read_from(p.id, past).is_some());
    if let Some((got, at)) = p.now() {
        panic!("the put of store B gave {got:?} at {at:?} after the own stop of store A: a stop of one store must not end the wait of another");
    }
    let t = r.manual.now();
    store_a.stop.stop_process();
    assert!(r.s.stop.is_set(), "the process part reaches store B");
    let Some((got, at)) = p.wait() else {
        panic!("the put of store B did not end at the first signal (the process part)");
    };
    assert!(matches!(got, Err(Error::Stopped)), "the put gave {got:?}: the process stop must end it with Stopped");
    assert_eq!(at, t, "the clock moved before the put ended");
    r.reads_back(&[], 0);
}
