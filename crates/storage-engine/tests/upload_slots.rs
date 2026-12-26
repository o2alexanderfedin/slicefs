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

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{JoinHandle, ThreadId};
use std::time::{Duration, Instant};
use storage::mem_shared::MemShared;
use storage::{PackName, SharedPacks};
use storage_engine::{BusySnapshot, Clock, Error, InScope, ManualClock, ObjectId, Store, Tuning, Writer};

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
    sliced: Mutex<std::collections::HashSet<ThreadId>>,
    /// When on, `slice` records the wait on the `ManualClock` and then gives
    /// `left` itself, as `SystemClock` does: one condvar wait blocks for the
    /// whole time that is left, unless a notify wakes it.
    whole: bool,
}

impl Spy {
    fn new(clock: Arc<ManualClock>, whole: bool) -> Arc<Spy> {
        Arc::new(Spy { clock, reads: Default::default(), sliced: Default::default(), whole })
    }

    /// The first time at or after `t` that `id` read, if there is one.
    fn first_read_from(&self, id: ThreadId, t: Duration) -> Option<Duration> {
        self.reads.lock().unwrap().get(&id)?.iter().copied().find(|r| *r >= t)
    }

    /// True when `id` has waited in slices.
    fn has_sliced(&self, id: ThreadId) -> bool {
        self.sliced.lock().unwrap().contains(&id)
    }
}

impl Clock for Spy {
    fn now(&self) -> Duration {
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
        self.sliced.lock().unwrap().insert(std::thread::current().id());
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
    /// When set, no write is held: each held write goes on.
    open: bool,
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
        if g.open || g.arm == 0 {
            drop(g);
            return self.m.write(name, data);
        }
        g.arm -= 1;
        g.held += 1;
        self.cv.notify_all();
        while !g.open {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        g.held -= 1;
        drop(g);
        self.m.write(name, data)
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

/// The result of a put on its own thread, and the time of the clock when it
/// returned.
type Got = (Result<ObjectId, Error>, Duration);

/// A put P that runs on its own thread.
struct Pending {
    rx: mpsc::Receiver<Got>,
    id: ThreadId,
}

impl Pending {
    /// The result, if P has returned.
    fn now(&self) -> Option<Got> {
        self.rx.try_recv().ok()
    }

    /// The result, when P returns within `EVENT` of real time.
    fn wait(&self) -> Option<Got> {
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
        let m = Arc::new(MemShared::new());
        let gate = Turnstile::new(&m);
        let mut s = Store::new(gate.clone(), m.clone(), std::env::temp_dir());
        s.t = t;
        let manual = ManualClock::new();
        let spy = Spy::new(manual.clone(), false);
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

    /// Starts P: a put of `data` on writer A, on its own thread.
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

    /// After the holds ended: each object of writer A reads back after a flush.
    fn reads_back(&mut self, more: &[Vec<u8>]) {
        self.gate.open();
        for r in self.fillers_done() {
            r.unwrap();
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
    r.reads_back(&[data.to_vec()]);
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
    r.gate.open();
    let id = r.a.put(data).unwrap();
    assert_eq!(r.a.get(&id).unwrap(), data);
    r.reads_back(&[data.to_vec()]);
}

// ── SC1, case 1: a full pack of many objects ─────────────────────────────────

#[test]
#[ignore = "red until 70-03: ENG-01 case 1"]
fn sc1_case1_a_put_waits_through_ten_rounds_of_store_progress() {
    let _dog = watchdog("sc1_case1_a_put_waits_through_ten_rounds_of_store_progress", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(10, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    ten_rounds(&mut r, &p, &data, 1);
}

#[test]
#[ignore = "red until 70-03: ENG-01 case 1"]
fn sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress() {
    let _dog = watchdog("sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress", DOG);
    let mut r = Two::case1();
    r.fill_a();
    let data = noise(11, OBJECT);
    let p = r.put_a(&data);
    r.wait_turn(&p, true);
    stall(&mut r, &p, &data, 1);
}
