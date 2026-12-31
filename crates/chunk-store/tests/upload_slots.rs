//! The criterion tests of Phase 70 (#734) on a real `ChunkStore`: a put of a
//! front that waits for a free upload slot. A test with an ignore text was
//! red on the phase base (`030a3894`) for the reason of the old rule; the
//! plan that its ignore text names makes it green. A test with no ignore
//! text is a guard: it passes on the base, and a later plan proves it with a
//! mutation.
//!
//! The rig: two fronts on clones of one `Store` (one shared
//! `Store::progress`). The upload slots of front A are held in a test backend
//! (`Turnstile`), and a put P of front A waits for a slot. Each test runs on
//! a `ManualClock`; real time only bounds the events of other threads.

use chunk_store::file::{FileReader, FileWriter};
use chunk_store::{ChunkProfile, ChunkStore, Error, ObjectId, Options};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{JoinHandle, ThreadId};
use std::time::{Duration, Instant};
use storage::mem_shared::MemShared;
use storage::{ErrorKind, PackName, SharedPacks, StoreError};
use storage_engine::{Clock, InScope, ManualClock, Store, Tuning};

/// The default stall limit of the slot wait (`mount.stall_limit`, 60 s).
const LIMIT: Duration = Duration::from_secs(60);
/// The time between two upload ends: just below the stall limit.
const ROUND: Duration = Duration::from_secs(59);
/// The upload ends of front B in a test with progress (590 s in all).
const ROUNDS: u32 = 10;
/// The real-time bound of a result of another thread.
const EVENT: Duration = Duration::from_secs(20);
/// The real time after which the watchdog of a test aborts the process.
const DOG: Duration = Duration::from_secs(300);
/// The most real time that a late return of the turnstile waits for a move
/// of the clock (see [`Turnstile::return_late`]).
const LATE_BOUND: Duration = Duration::from_millis(200);
/// The size of an object of the rig (a pack of one object).
const OBJECT: usize = 1500;
const MIB: usize = 1 << 20;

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

/// Waits (real time, at most `bound`) until `cond` is true; else the test
/// fails with `what`.
fn until_within(bound: Duration, what: &dyn Fn() -> String, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + bound;
    while !cond() {
        assert!(Instant::now() < end, "{}", what());
        // real time: event poll: the held-writes count of the test backend, or a slot wait on the clock
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// [`until_within`] with a bound of 5 s.
fn until(what: &dyn Fn() -> String, cond: impl FnMut() -> bool) {
    until_within(Duration::from_secs(5), what, cond);
}

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`.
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

/// A store clock for a test: it passes each call to a `ManualClock`, and
/// keeps each thread that waited in slices.
struct Spy {
    clock: Arc<ManualClock>,
    sliced: Mutex<std::collections::HashSet<ThreadId>>,
    /// When on, `slice` records the wait on the `ManualClock` and then gives
    /// `left` itself, as `SystemClock` does: one condvar wait blocks for the
    /// whole time that is left (up to the wake cap of the writer), unless a
    /// notify wakes it.
    whole: std::sync::atomic::AtomicBool,
}

impl Spy {
    fn new(clock: Arc<ManualClock>) -> Arc<Spy> {
        Arc::new(Spy { clock, sliced: Default::default(), whole: Default::default() })
    }

    /// Turns the `whole` mode on.
    fn whole(&self) {
        self.whole.store(true, Ordering::SeqCst);
    }

    /// True when `id` has waited in slices.
    fn has_sliced(&self, id: ThreadId) -> bool {
        self.sliced.lock().unwrap().contains(&id)
    }
}

impl Clock for Spy {
    fn now(&self) -> Duration {
        self.clock.now()
    }

    fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    fn slice(&self, left: Duration, s: InScope) -> Duration {
        let got = self.clock.slice(left, s);
        // Mark only after the clock has the record of the wait: a test that
        // sees the mark moves the clock at once.
        self.sliced.lock().unwrap().insert(std::thread::current().id());
        if self.whole.load(Ordering::SeqCst) { left } else { got }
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
    /// The held writes that have ended.
    ended: u64,
    /// When set, no write is held: each held write goes on.
    open: bool,
    /// When set, each write fails at once (see `fail_writes`).
    fail: bool,
}

/// A backend that holds the next `n` pack writes after `hold_next(n)`, on any
/// thread, and passes every other write at once. Its waits are std condvar
/// events, never the clock.
struct Turnstile {
    m: Arc<MemShared>,
    st: Mutex<Gate>,
    cv: Condvar,
    /// With a clock and a time: see [`Turnstile::return_late`].
    late: Mutex<Option<(Arc<ManualClock>, Duration)>>,
}

impl Turnstile {
    fn new(m: &Arc<MemShared>) -> Arc<Turnstile> {
        Arc::new(Turnstile { m: m.clone(), st: Mutex::new(Gate::default()), cv: Condvar::new(), late: Mutex::new(None) })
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
        let mut g = self.lock();
        assert!(g.held > 0, "no write is held");
        let target = g.ended + 1;
        g.go += 1;
        self.cv.notify_all();
        while g.ended < target {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// While `on`, each pack write fails at once with an error that is not
    /// unclear (`NoSpace`), so the engine does not try it again on the
    /// clock; it stores nothing.
    fn fail_writes(&self, on: bool) {
        self.lock().fail = on;
    }

    /// From now on, a held write that ended returns to the engine only after
    /// `clock` moved by `by` (or after `LATE_BOUND` of real time): the gap
    /// between the end of the write in the backend and the end of the upload
    /// in the engine is then long. A test that steps the clock in that gap
    /// skips an upload end for a waiter of a slot.
    fn return_late(&self, clock: Arc<ManualClock>, by: Duration) {
        *self.late.lock().unwrap_or_else(PoisonError::into_inner) = Some((clock, by));
    }

    /// Ends the hold: each held write goes on, and no later write is held.
    fn open(&self) {
        let mut g = self.lock();
        g.open = true;
        g.arm = 0;
        drop(g);
        self.cv.notify_all();
    }
}

impl SharedPacks for Turnstile {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        let mut g = self.lock();
        if g.fail {
            return Err(StoreError::with(ErrorKind::NoSpace, "write", "the turnstile fails this write"));
        }
        if g.open || g.arm == 0 {
            drop(g);
            return self.m.write(name, data);
        }
        g.arm -= 1;
        g.held += 1;
        self.cv.notify_all();
        while !g.open && g.go == 0 {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        if !g.open {
            g.go -= 1;
        }
        g.held -= 1;
        drop(g);
        let r = self.m.write(name, data);
        self.lock().ended += 1;
        self.cv.notify_all();
        let late = self.late.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some((clock, by)) = late {
            let (t, end) = (clock.now(), Instant::now() + LATE_BOUND);
            while clock.now() < t + by && Instant::now() < end {
                // real time: event poll: a move of the test clock, bounded by LATE_BOUND (a late return of a held write to the engine)
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        r
    }
    fn read(&self, name: PackName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        self.m.read(name, off, buf)
    }
    fn remove(&self, names: &[PackName]) -> storage::Result<()> {
        self.m.remove(names)
    }
    fn each(&self, f: &mut dyn FnMut(storage::Listed) -> storage::Result<()>) -> storage::Result<()> {
        self.m.each(f)
    }
    fn snap_write(&self, name: storage::SnapName, from: &std::fs::File) -> storage::Result<()> {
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

/// The result of a call on its own thread (a put gives an `ObjectId`, a
/// sync or a close gives `()`), and the time of the clock when it returned.
type Got<T = ObjectId> = (Result<T, Error>, Duration);

/// A call (a put P, a sync or a close) that runs on its own thread.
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

/// Two fronts on clones of one `Store` (one shared `Store::progress`), on a
/// [`Turnstile`] and a [`Spy`] clock.
struct Fronts {
    gate: Arc<Turnstile>,
    manual: Arc<ManualClock>,
    spy: Arc<Spy>,
    s: Store,
    a: Arc<ChunkStore>,
    b: Arc<ChunkStore>,
    /// The objects that the helper threads of front A put.
    filled: Vec<Vec<u8>>,
    fillers: Vec<JoinHandle<Vec<Result<ObjectId, Error>>>>,
    _dir: tempfile::TempDir,
}

impl Fronts {
    /// Fronts on a store with `t` and the chunk profile `profile`.
    fn new(t: Tuning, profile: ChunkProfile) -> Fronts {
        let dir = tempfile::tempdir().unwrap();
        let m = Arc::new(MemShared::new());
        let gate = Turnstile::new(&m);
        let mut s = Store::new(gate.clone(), m.clone(), dir.path().join("scratch"));
        s.t = t;
        let manual = ManualClock::new();
        let spy = Spy::new(manual.clone());
        s.clock = spy.clone();
        let opts = || Options { profile, ..Options::default() };
        let a = Arc::new(ChunkStore::new(s.clone(), opts()).unwrap());
        let b = Arc::new(ChunkStore::new(s.clone(), opts()).unwrap());
        Fronts { gate, manual, spy, s, a, b, filled: Vec::new(), fillers: Vec::new(), _dir: dir }
    }

    /// Case 1 of `store_in`: a full pack of many objects (here one object
    /// each), uploaded on the thread of the put.
    fn case1() -> Fronts {
        Fronts::new(Tuning { pack_objects: 1, seals_in_flight: 2, ..Tuning::default() }, ChunkProfile::DEFAULT)
    }

    /// Puts `data` on front A on a new thread named `name`.
    fn spawn_puts(&self, name: &str, data: Vec<Vec<u8>>) -> JoinHandle<Vec<Result<ObjectId, Error>>> {
        let a = self.a.clone();
        std::thread::Builder::new().name(name.to_string()).spawn(move || data.iter().map(|d| a.put(d)).collect()).unwrap()
    }

    /// Fills the two slots of front A with held uploads: each put after the
    /// first seals a pack, and its upload holds the thread of the put.
    fn fill_a(&mut self) {
        self.gate.hold_next(2);
        let data: Vec<Vec<u8>> = (1..=3).map(|n| noise(n, OBJECT)).collect();
        self.fillers.push(self.spawn_puts("held-1", data[..2].to_vec()));
        self.gate.wait_held(1);
        self.fillers.push(self.spawn_puts("held-2", data[2..].to_vec()));
        self.gate.wait_held(2);
        self.filled = data;
    }

    /// Starts P: a put of `data` on front A, on its own thread; waits until P
    /// waits for a slot on the clock (a slice).
    fn put_a(&self, data: &[u8]) -> Pending {
        let (tx, rx) = mpsc::channel();
        let (a, manual, data) = (self.a.clone(), self.manual.clone(), data.to_vec());
        let h = std::thread::Builder::new()
            .name("p".to_string())
            .spawn(move || {
                let got = a.put(&data);
                tx.send((got, manual.now())).ok();
            })
            .unwrap();
        let p = Pending { rx, id: h.thread().id() };
        until(&|| "the put does not wait for a slot on the clock".to_string(), || self.spy.has_sliced(p.id));
        p
    }

    /// A tracked loop of the clock that runs `event(k)` at `every * k` after
    /// `start` for k in 1..=`rounds`; it ends early when `event` gives false.
    fn script(&self, name: &str, start: Duration, every: Duration, rounds: u32, event: impl Fn(u32) -> bool + Send + 'static) -> JoinHandle<()> {
        let manual = self.manual.clone();
        let (ready_tx, ready) = mpsc::channel();
        let track = name.to_string();
        let h = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let _track = manual.track(&track);
                ready_tx.send(()).ok();
                for k in 1..=rounds {
                    let at = start + every * k;
                    let now = manual.now();
                    if at > now {
                        manual.sleep(at - now);
                    }
                    if !event(k) {
                        break;
                    }
                }
            })
            .unwrap();
        // real time: watchdog: the script thread has its track before the clock moves
        ready.recv_timeout(EVENT).expect("the script has its track on the clock");
        h
    }

    /// Front B ends one upload every 59 s from `start`, `rounds` times: it puts
    /// one object and syncs, so its pack passes the turnstile (no hold is
    /// armed then) and `Store::progress` moves.
    fn rounds_b(&self, start: Duration, rounds: u32) -> JoinHandle<()> {
        let (b, progress) = (self.b.clone(), self.s.progress.clone());
        self.script("the rounds of front B", start, ROUND, rounds, move |k| {
            let before = progress.load(Ordering::Acquire);
            b.put(&noise(100 + u64::from(k), OBJECT)).unwrap();
            b.sync().unwrap();
            assert!(progress.load(Ordering::Acquire) > before, "round {k} of front B ended no upload");
            true
        })
    }

    /// Joins the helper threads of front A.
    fn fillers_done(&mut self) -> Vec<Result<ObjectId, Error>> {
        self.fillers.drain(..).flat_map(|h| h.join().unwrap()).collect()
    }

    /// After the holds ended: each object of front A reads back after a sync.
    fn reads_back(&mut self, more: &[Vec<u8>]) {
        self.gate.open();
        for r in self.fillers_done() {
            r.unwrap();
        }
        self.a.sync().unwrap();
        for d in self.filled.iter().chain(more) {
            assert_eq!(&self.a.read(&storage_engine::object_id(d)).unwrap(), d);
        }
    }
}

/// Ends one held upload of `gate` and returns when the engine has counted
/// the end of that upload (`Store::progress` moved), not only when its write
/// in the backend ended: a waiter of a slot sees the count, and the engine
/// adds to it after the backend returns (on the upload thread, off the
/// clock). A test that steps the clock after the end in the backend and
/// before the count let a writer see no upload end for two rounds (118 s)
/// and give the busy error of the stall (CI of PR #850, under coverage).
fn end_one_upload(gate: &Turnstile, progress: &AtomicU64) {
    let before = progress.load(Ordering::Acquire);
    gate.release_one();
    until_within(EVENT, &|| "the engine did not count the end of the released upload".to_string(), || progress.load(Ordering::Acquire) != before);
}

impl Drop for Fronts {
    /// The drop guard of the holds: also when a test fails, each held write
    /// goes on, so no thread of the test stays blocked.
    fn drop(&mut self) {
        self.gate.open();
    }
}

/// SC1 on fronts: front A has its two slots held; P waits while front B (on a
/// clone of the same `Store`) ends an upload every 59 s for 10 rounds. P gets
/// no busy error; when the holds end, P gives Ok and reads back. On the base:
/// the error of the busy mark at 10 s.
#[test]
fn sc1_a_front_put_waits_while_another_front_of_the_store_ends_uploads() {
    let _dog = watchdog("sc1_a_front_put_waits_while_another_front_of_the_store_ends_uploads", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let data = noise(10, OBJECT);
    let p = r.put_a(&data);
    let start = r.manual.now();
    let script = r.rounds_b(start, ROUNDS);
    for k in 1..=ROUNDS {
        r.manual.advance(ROUND);
        if let Some((got, at)) = p.now() {
            panic!("the front put gave {got:?} at {at:?} (round {k}) while front B ended an upload every {ROUND:?}");
        }
    }
    script.join().expect("the rounds of front B");
    r.gate.open();
    let Some((got, at)) = p.wait() else {
        panic!("the front put did not return after the held uploads ended");
    };
    let id = got.unwrap_or_else(|e| panic!("the front put gave {e:?} at {at:?} while front B ended an upload every {ROUND:?}"));
    assert!(at >= start + ROUND * ROUNDS, "the put returned at {at:?}, before the last round");
    assert_eq!(r.a.read(&id).unwrap(), data);
    r.reads_back(&[data]);
}

/// IN-04 of the Phase 70 review: with no upload end, P gives the busy
/// error at exactly the stall limit, and its text says that no pack upload
/// of the store ended for that time.
#[test]
fn a_front_put_with_no_upload_end_gives_the_stall_text_at_the_stall_limit() {
    let _dog = watchdog("a_front_put_with_no_upload_end_gives_the_stall_text_at_the_stall_limit", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let p = r.put_a(&noise(15, OBJECT));
    let start = r.manual.now();
    r.manual.advance(LIMIT - Duration::from_secs(1));
    if let Some((got, at)) = p.now() {
        panic!("the front put gave {got:?} at {at:?}, before the stall limit");
    }
    r.manual.advance(Duration::from_secs(1));
    let Some((got, at)) = p.wait() else {
        panic!("the front put did not return at the stall limit");
    };
    let e = got.expect_err("the front put gave Ok with no upload end");
    assert!(chunk_store::is_store_busy(&e), "{e}");
    assert!(e.to_string().contains("no pack upload of the store ended for 60 s"), "{e}");
    assert_eq!(at, start + LIMIT, "the busy error came at {at:?}");
    r.reads_back(&[]);
}

/// SC3: the lease of front A renews at each `renew_every` (15 s) while P
/// waits through three stall periods (180 s) in which front B ends an upload
/// every 59 s. Each of the 12 renewals is Ok, and P gives Ok when the holds
/// end. On the base: P fails at 10 s.
#[test]
fn sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods() {
    let _dog = watchdog("sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let data = noise(20, OBJECT);
    let p = r.put_a(&data);
    let start = r.manual.now();
    let every = Tuning::default().renew_every();
    let periods = 3 * LIMIT;
    let renewals = (periods.as_secs() / every.as_secs()) as u32;
    assert_eq!(renewals, 12);
    let oks = Arc::new(AtomicUsize::new(0));
    let (a, count) = (r.a.clone(), oks.clone());
    let renew = r.script("the renew loop of front A", start, every, renewals, move |k| match a.renew() {
        Ok(()) => {
            count.fetch_add(1, Ordering::SeqCst);
            true
        }
        Err(e) => panic!("renewal {k} gave {e:?}"),
    });
    let script = r.rounds_b(start, (periods.as_secs() / ROUND.as_secs()) as u32);
    for k in 1..=renewals {
        r.manual.advance(every);
        if let Some((got, at)) = p.now() {
            panic!("the front put gave {got:?} at {at:?} (renewal {k}) while front B ended an upload every {ROUND:?}");
        }
    }
    renew.join().expect("the renew loop");
    script.join().expect("the rounds of front B");
    assert_eq!(oks.load(Ordering::SeqCst), 12, "each renewal is Ok");
    r.gate.open();
    let Some((got, at)) = p.wait() else {
        panic!("the front put did not return after the held uploads ended");
    };
    let id = got.unwrap_or_else(|e| panic!("the front put gave {e:?} at {at:?}"));
    assert!(at >= start + periods, "the put returned at {at:?}, before three stall periods");
    assert_eq!(r.a.read(&id).unwrap(), data);
    r.reads_back(&[data]);
}

/// SC2: `close()` on another thread wakes the waiting put P by its notify.
/// P ends with the error of a stopped call ("the call was stopped", not a
/// busy error), with no clock move, long before the stall. When the holds
/// end, `close()` returns Ok, and every object that front A put before P
/// reads back. On the base: P does not end.
///
/// The stall limit and the wake cap of front A are 1 h, and the clock gives
/// each slice whole (IN-05 of the Phase 70 review): a waiter that gets no
/// notify sleeps for an hour, so the event bound of the test fails.
#[test]
fn sc2_close_wakes_a_waiting_put_and_returns() {
    let _dog = watchdog("sc2_close_wakes_a_waiting_put_and_returns", DOG);
    let hour = Duration::from_secs(3600);
    let mut r = Fronts::new(Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: hour, ..Tuning::default() }, ChunkProfile::DEFAULT);
    r.spy.whole();
    r.a.set_slot_wake(hour).unwrap();
    r.fill_a();
    let data = noise(30, OBJECT);
    let p = r.put_a(&data);
    let t = r.manual.now();
    let (tx, closed) = mpsc::channel();
    let a = r.a.clone();
    std::thread::Builder::new().name("close".to_string()).spawn(move || tx.send(a.close()).ok()).unwrap();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at close(): no notify woke it (its slice lasts an hour)");
    };
    match &got {
        Err(Error::Io(e)) if e.to_string() == "the call was stopped" => {}
        other => panic!("the put gave {other:?} at {at:?}: close() must end it with the error of a stopped call"),
    }
    assert!(!chunk_store::is_store_busy(got.as_ref().unwrap_err()), "close() ended the put with a busy error");
    assert_eq!(at, t, "the put returned at {at:?}, not at once ({t:?}): the stall is at {:?}", t + hour);
    assert_eq!(r.manual.now(), t, "the clock moved");
    r.gate.open();
    // real time: watchdog: the bound of close() on its own thread after the holds end
    let c = closed.recv_timeout(EVENT).expect("close() returns after the holds end");
    assert!(c.is_ok(), "close() gave {c:?}");
    for f in r.fillers_done() {
        f.unwrap();
    }
    let reader = ChunkStore::new(r.s.clone(), Options { read_only: true, ..Options::default() }).unwrap();
    for d in &r.filled {
        assert_eq!(&reader.read(&storage_engine::object_id(d)).unwrap(), d);
    }
}

/// D-07: a close whose flush fails clears the close flag, so the front stays
/// usable. Every write fails while `close()` flushes, and `close()` gives an
/// error. Then the writes work again. A later put that has to wait (both
/// slots held) gets its slot when one upload ends, and gives Ok, not the
/// error of a closing front.
#[test]
fn sc2_a_failed_close_does_not_leave_the_front_closing() {
    let _dog = watchdog("sc2_a_failed_close_does_not_leave_the_front_closing", DOG);
    let mut r = Fronts::case1();
    let first = noise(40, OBJECT);
    r.a.put(&first).unwrap();
    r.gate.fail_writes(true);
    let c = r.a.close();
    assert!(c.is_err(), "close() gave {c:?} while every write failed");
    r.gate.fail_writes(false);
    // The writes work again: the sync uploads the pack that the close did
    // not write.
    r.a.sync().unwrap();
    assert_eq!(r.a.read(&storage_engine::object_id(&first)).unwrap(), first);
    r.fill_a();
    let data = noise(41, OBJECT);
    let p = r.put_a(&data);
    let t = r.manual.now();
    r.gate.release_one();
    let Some((got, at)) = p.wait() else {
        panic!("the waiting put did not end at the upload end");
    };
    let id = got.unwrap_or_else(|e| panic!("the put gave {e:?} at {at:?}: a failed close left the front closing"));
    assert_eq!(r.manual.now(), t, "the clock moved");
    assert_eq!(r.a.read(&id).unwrap(), data);
    r.reads_back(&[data, first]);
}

/// ENG-01 on file writers: 8 `FileWriter`s of 8 MiB each on 8 threads, on a
/// big-chunk profile (1/2/4 MiB chunks: each window above 1 MiB goes through
/// `WINDOW`) with two large slots. Every pack write is held. The clock moves
/// 59 s only when a writer waits for a large slot on the clock, and at each
/// such step one held upload ends. So each step is a step of a real slot
/// wait. Every writer stores its file with no busy error, and every file
/// reads back. With the old fixed wait (a busy error 10 s after the first
/// turn), the first step fails.
#[test]
fn eight_file_writers_with_big_chunks_store_all_while_uploads_end_every_59_s() {
    let _dog = watchdog("eight_file_writers_with_big_chunks_store_all_while_uploads_end_every_59_s", DOG);
    eight_file_writers(false);
}

/// The test above with a backend that returns each held write to the engine
/// late (after the clock moved two rounds, see [`Turnstile::return_late`]): the gap in
/// which the end of an upload is in the backend but not yet in the count of
/// the engine is long. The rig steps the clock only after the engine counted
/// the end ([`end_one_upload`]), so every writer still stores its file. With
/// a step after the end in the backend only, a writer gave the busy error of
/// the stall (as in the CI of PR #850 under coverage, where that gap was
/// slow by itself).
#[test]
fn eight_file_writers_store_all_also_when_the_backend_returns_late() {
    let _dog = watchdog("eight_file_writers_store_all_also_when_the_backend_returns_late", DOG);
    eight_file_writers(true);
}

/// The body of the two tests above; `late`: [`Turnstile::return_late`].
fn eight_file_writers(late: bool) {
    let profile = ChunkProfile::new(MIB as u32, 2 * MIB as u32, 4 * MIB as u32).unwrap();
    let r = Fronts::new(Tuning { large_seals_in_flight: Some(2), ..Tuning::default() }, profile);
    if late {
        // Two rounds: a writer that waits for a slot then sees no upload end
        // for more than the stall limit when the clock moves in the gap.
        r.gate.return_late(r.manual.clone(), 2 * ROUND);
    }
    let (writers, total, piece) = (8u64, 8 * MIB, MIB);
    r.gate.hold_next(usize::MAX / 2);
    // The writers that ended, with Ok or with an error.
    let ended = Arc::new(AtomicUsize::new(0));
    let jobs: Vec<JoinHandle<Result<ObjectId, Error>>> = (0..writers)
        .map(|w| {
            let (a, ended) = (r.a.clone(), ended.clone());
            std::thread::Builder::new()
                .name(format!("file-writer-{w}"))
                .spawn(move || {
                    let data = noise(500 + w, total);
                    let mut fw = FileWriter::new();
                    let key = data.chunks(piece).try_for_each(|part| fw.write(&a, part)).and_then(|()| fw.finish(&a));
                    ended.fetch_add(1, Ordering::SeqCst);
                    key
                })
                .unwrap()
        })
        .collect();
    let start = r.manual.now();
    // One held upload ends at each step of the clock while a writer is not
    // done. When a writer waits for a slot, both large uploads are held.
    let (gate, left, progress) = (r.gate.clone(), ended.clone(), r.s.progress.clone());
    let all = writers as usize;
    let rounds = 10_000;
    let ends = r.script("the upload ends", start, ROUND, rounds, move |_| {
        until_within(EVENT, &|| "no write is held while a writer is not done".to_string(), || {
            gate.held() > 0 || left.load(Ordering::SeqCst) == all
        });
        let more = left.load(Ordering::SeqCst) < all;
        if more {
            end_one_upload(&gate, &progress);
        }
        more
    });
    // The clock moves only while a writer waits for a slot on the clock (a
    // writer that cuts and hashes does not use the clock).
    // One look decides: a writer can be out of its slice for a moment
    // between two slices of the same wait.
    let waits = || r.manual.describe().contains("file-writer-");
    let mut steps = 0u32;
    loop {
        let mut waiting = false;
        until_within(EVENT, &|| format!("no writer waits on the clock and not all are done: {}", r.manual.describe()), || {
            waiting = waits();
            waiting || ended.load(Ordering::SeqCst) == all
        });
        if !waiting {
            break;
        }
        assert!(steps < rounds, "the writers did not end in {rounds} steps");
        r.manual.advance(ROUND);
        steps += 1;
    }
    let used = r.manual.now() - start;
    // The script sees that all writers are done at its next round.
    r.manual.advance(ROUND);
    ends.join().expect("the upload ends");
    r.gate.open();
    let keys: Vec<ObjectId> = jobs
        .into_iter()
        .enumerate()
        .map(|(w, j)| {
            j.join().unwrap().unwrap_or_else(|e| {
                panic!("writer {w} gave {e:?} after {used:?}: a file writer must wait for a slot while uploads end")
            })
        })
        .collect();
    r.a.sync().unwrap();
    for (w, key) in keys.iter().enumerate() {
        let mut fr = FileReader::open(&r.a, *key).unwrap();
        assert_eq!(fr.len(), total as u64);
        assert!(fr.read(&r.a, 0, total).unwrap() == noise(500 + w as u64, total), "writer {w}");
    }
    assert!(steps > 0, "no writer waited for a slot on the clock: the test did not run the case");
    assert!(used >= ROUND, "the writers did not wait for an upload end: {used:?}");
}

/// The rig step [`end_one_upload`] returns only when the engine has counted
/// the end of the released upload (`Store::progress` moved), also when the
/// backend returns the write to the engine late. A step that returned at the
/// end of the write in the backend let the test move the clock before the
/// count (CI of PR #850).
#[test]
fn ending_one_held_upload_waits_until_the_engine_counted_it() {
    let _dog = watchdog("ending_one_held_upload_waits_until_the_engine_counted_it", DOG);
    let r = Fronts::case1();
    r.gate.return_late(r.manual.clone(), ROUND);
    r.gate.hold_next(1);
    let first = noise(60, OBJECT);
    let putter = r.spawn_puts("held-1", vec![first.clone(), noise(61, OBJECT)]);
    r.gate.wait_held(1);
    let before = r.s.progress.load(Ordering::Acquire);
    end_one_upload(&r.gate, &r.s.progress);
    let after = r.s.progress.load(Ordering::Acquire);
    for got in putter.join().unwrap() {
        got.unwrap();
    }
    assert!(after > before, "the step returned before the engine counted the end of the upload ({before} -> {after})");
    assert_eq!(r.a.read(&storage_engine::object_id(&first)).unwrap(), first);
}

// ── Owner answer Q3 of Phase 71: `sync` and `close` end at the stall ─────────

impl Fronts {
    /// Row 2 of the flush waits: `n` helper threads (at most 2) each put one
    /// object on front A and sync. Each sync seals the open pack and uploads
    /// it on its helper thread, where the upload holds. After it the open
    /// packs of front A are empty: a sync or a close of front A seals
    /// nothing and waits only for the packs of the helpers.
    fn seal_a(&mut self, n: usize) {
        self.gate.hold_next(n);
        for k in 1..=n {
            let d = noise(200 + k as u64, OBJECT);
            let (a, put) = (self.a.clone(), d.clone());
            let h = std::thread::Builder::new()
                .name(format!("sealed-{k}"))
                .spawn(move || {
                    let got = a.put(&put);
                    let synced = a.sync().map(|()| storage_engine::object_id(&put));
                    vec![got, synced]
                })
                .unwrap();
            self.fillers.push(h);
            self.gate.wait_held(k);
            self.filled.push(d);
        }
    }

    /// Runs `call` on front A on its own thread named `name`.
    fn call_a(&self, name: &str, call: impl FnOnce(&ChunkStore) -> Result<(), Error> + Send + 'static) -> Pending<()> {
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

    /// True when the thread `id` waits on the clock within 5 s of real time.
    /// A test uses it as a soft gate before it moves the clock: a wait with
    /// no clock never slices, and the test then fails at its result with the
    /// reason of the missing rule, not here.
    fn waits_on_clock(&self, id: ThreadId) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if self.spy.has_sliced(id) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            // real time: event poll: a wait of a sync or a close on the clock; false at the bound, and the test then fails at its result
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Q3 on a front: `sync` of front A waits for the two packs that the helper
/// threads sealed (row 2). With no upload end it gives the busy error at
/// exactly the stall limit: `is_store_busy` knows it, and its text names
/// the stall. After the holds end, each object reads back.
#[test]
fn sync_ends_with_busy_at_the_stall_and_is_store_busy() {
    let _dog = watchdog("sync_ends_with_busy_at_the_stall_and_is_store_busy", DOG);
    let mut r = Fronts::case1();
    r.seal_a(2);
    let f = r.call_a("sync", |a| a.sync());
    let sliced = r.waits_on_clock(f.id);
    let start = r.manual.now();
    r.manual.advance(LIMIT - Duration::from_secs(1));
    if let Some((got, at)) = f.now() {
        panic!("the sync gave {got:?} at {at:?}, before the stall limit");
    }
    r.manual.advance(Duration::from_secs(1));
    let Some((got, at)) = f.wait() else {
        panic!("no Busy at the stall limit: the flush wait has no limit");
    };
    assert!(sliced, "the sync did not wait on the clock before the clock moved");
    let e = got.expect_err("the sync gave Ok with no upload end");
    assert!(chunk_store::is_store_busy(&e), "{e}");
    assert!(e.to_string().contains("no pack upload of the store ended for 60 s"), "{e}");
    assert_eq!(at, start + LIMIT, "the busy error came at {at:?}");
    assert_eq!(r.s.busy.snapshot().slot_wait, 1, "the stall of the sync did not count once on busy.slot_wait");
    r.reads_back(&[]);
}

/// Q3 on a front: `close()` waits while the uploads of front A end, one every
/// 59 s, past the stall limit (118 s in all), and gives Ok. Both slots of
/// front A hold uploads and its open pack has an object (row 1). Each round
/// ends its upload with `end_one_upload` (the #851 rule: the engine counted
/// it), and only then the clock moves. Every object that front A put reads
/// back through a new reader.
#[test]
fn close_with_held_uploads_waits_while_uploads_end_and_returns_ok() {
    let _dog = watchdog("close_with_held_uploads_waits_while_uploads_end_and_returns_ok", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let c = r.call_a("close", |a| a.close());
    r.waits_on_clock(c.id);
    let start = r.manual.now();
    let progress = r.s.progress.clone();
    for k in 1..=2u32 {
        r.manual.advance(ROUND);
        if let Some((got, at)) = c.now() {
            panic!("close() gave {got:?} at {at:?} (round {k}) while the uploads of front A ended every {ROUND:?}");
        }
        end_one_upload(&r.gate, &progress);
    }
    let Some((got, at)) = c.wait() else {
        panic!("close() did not return after the held uploads ended");
    };
    got.unwrap_or_else(|e| panic!("close() gave {e:?} at {at:?} while the uploads of front A ended every {ROUND:?}"));
    assert!(at >= start + 2 * ROUND, "close() returned at {at:?}, before the last round");
    for f in r.fillers_done() {
        f.unwrap();
    }
    let reader = ChunkStore::new(r.s.clone(), Options { read_only: true, ..Options::default() }).unwrap();
    for d in &r.filled {
        assert_eq!(&reader.read(&storage_engine::object_id(d)).unwrap(), d);
    }
}

/// Q3 on a front: with no upload end, `close()` gives the busy error at
/// exactly the stall limit (`is_store_busy`). A busy close leaves the front
/// usable and drops nothing: after the holds end, a put and a second
/// `close()` give Ok, and every object reads back through a new reader.
#[test]
fn close_gives_busy_at_the_stall_and_leaves_the_front_usable() {
    let _dog = watchdog("close_gives_busy_at_the_stall_and_leaves_the_front_usable", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let c = r.call_a("close", |a| a.close());
    let sliced = r.waits_on_clock(c.id);
    let start = r.manual.now();
    r.manual.advance(LIMIT - Duration::from_secs(1));
    if let Some((got, at)) = c.now() {
        panic!("close() gave {got:?} at {at:?}, before the stall limit");
    }
    r.manual.advance(Duration::from_secs(1));
    let Some((got, at)) = c.wait() else {
        panic!("no Busy at the stall limit: the flush wait of close() has no limit");
    };
    assert!(sliced, "close() did not wait on the clock before the clock moved");
    let e = got.expect_err("close() gave Ok with no upload end");
    assert!(chunk_store::is_store_busy(&e), "{e}");
    assert_eq!(at, start + LIMIT, "the busy error came at {at:?}");
    r.gate.open();
    for f in r.fillers_done() {
        f.unwrap();
    }
    // The close flag is clear and the front is open: a put works, and a second
    // close gives Ok.
    let more = noise(50, OBJECT);
    r.a.put(&more).unwrap();
    r.a.close().unwrap();
    let reader = ChunkStore::new(r.s.clone(), Options { read_only: true, ..Options::default() }).unwrap();
    for d in r.filled.iter().chain(std::iter::once(&more)) {
        assert_eq!(&reader.read(&storage_engine::object_id(d)).unwrap(), d);
    }
}

/// Plan 71-18, the embedder case: a program puts, the put gives the busy
/// error at the stall limit (no upload of the store ended), and the program
/// then calls `close()`. The close ends with the busy error at once, with no
/// move of the clock: the store made no progress since the give-up, so a
/// second stall limit would only wait. Before, the flush of the close waited
/// a whole second stall limit. After the holds end, the front is usable and
/// a second close gives Ok.
#[test]
fn a_close_after_a_busy_put_with_no_progress_ends_at_once() {
    let _dog = watchdog("a_close_after_a_busy_put_with_no_progress_ends_at_once", DOG);
    let mut r = Fronts::case1();
    r.fill_a();
    let p = r.put_a(&noise(16, OBJECT));
    let start = r.manual.now();
    r.manual.advance(LIMIT - Duration::from_secs(1));
    assert!(p.now().is_none(), "the put ended before the stall limit");
    r.manual.advance(Duration::from_secs(1));
    let (got, at) = p.wait().expect("the put did not end at the stall limit");
    assert!(got.as_ref().is_err_and(|e| chunk_store::is_store_busy(e)), "the put gave {got:?}");
    assert_eq!(at, start + LIMIT);
    let c = r.call_a("close", |a| a.close());
    let t = Instant::now();
    let (got, at) = loop {
        if let Some(got) = c.now() {
            break got;
        }
        assert!(!r.spy.has_sliced(c.id), "close() after a busy put waits on the clock: it does not end at once");
        // real time: event-wait: the bound of the result of the close on its own thread
        assert!(t.elapsed() < EVENT, "close() gave no result");
        std::thread::yield_now();
    };
    let e = got.expect_err("close() gave Ok with no upload end");
    assert!(chunk_store::is_store_busy(&e), "{e}");
    assert_eq!(at, start + LIMIT, "close() ended at {at:?}, not at once");
    r.gate.open();
    for f in r.fillers_done() {
        f.unwrap();
    }
    r.a.close().unwrap();
    let reader = ChunkStore::new(r.s.clone(), Options { read_only: true, ..Options::default() }).unwrap();
    for d in &r.filled {
        assert_eq!(&reader.read(&storage_engine::object_id(d)).unwrap(), d);
    }
}
