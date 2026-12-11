//! A full pack uploads with no writer lock held, and at most
//! `seals_in_flight` packs upload at the same time.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use storage::mem_shared::{MemShared, Switch};
use storage::{PackName, SharedPacks};
use storage_engine::{Clock, Error, InScope, ManualClock, ObjectId, Reader, Store, Tuning, Writer};

const OBJECT: usize = 1500;

fn store(m: &Arc<MemShared>, t: Tuning) -> Store {
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    s.t = t;
    s
}

fn branch(s: &Store) -> Writer {
    Writer::open_branch(s, "b", &mut |_, _| Ok(())).unwrap()
}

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

fn packs_of(m: &MemShared) -> Vec<PackName> {
    let mut names = Vec::new();
    m.each(&mut |l| {
        names.push(l.name);
        Ok(())
    })
    .unwrap();
    names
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

/// The real time after which the watchdog of a test aborts the process.
const LIMIT: Duration = Duration::from_secs(60);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A call that waits for a parked upload never
/// returns (the test lets the upload go only after the call), so the watchdog
/// turns that hang into a failure.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // real time: fixed wait (watchdog): a hang guard, not a check of how long a call takes
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            eprintln!("watchdog: test {name} did not finish in {} s", limit.as_secs());
            std::process::abort();
        }
    });
    tx
}

/// Waits until the test backend has `n` parked pack writes.
fn wait_held(m: &MemShared, n: usize) {
    until(&|| format!("held writes: {}", m.held_writes()), || m.held_writes() == n);
}

fn pairs(r: &Reader, put: &[(ObjectId, Vec<u8>)]) {
    for (id, data) in put {
        assert_eq!(&r.get(id).unwrap(), data);
    }
}

/// The put and the gets return while the upload of the full pack is still
/// parked: the test lets the upload go only after them, so a call that waited
/// for it would never return, and the watchdog fails the test.
#[test]
fn put_passes_a_held_seal() {
    let _dog = watchdog("put_passes_a_held_seal", LIMIT);
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            pack_objects: 2,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n, OBJECT)).collect();
    m.hold_writes(true);
    let mut put = Vec::new();
    std::thread::scope(|sc| {
        // The third put fills the pack, and its upload waits in the backend.
        let a = sc.spawn(|| data[..3].iter().map(|d| w.put(d).unwrap()).collect::<Vec<_>>());
        wait_held(&m, 1);
        let id4 = w.put(&data[3]).unwrap();
        assert_eq!(w.get(&id4).unwrap(), data[3], "from the open pack");
        let first = storage_engine::object_id(&data[0]);
        assert_eq!(w.get(&first).unwrap(), data[0], "from the pack that waits");
        assert!(w.contains(&first).unwrap());
        assert_eq!(m.held_writes(), 1, "the calls returned while the upload is parked");
        m.hold_writes(false);
        let ids = a.join().unwrap();
        put.extend(ids.into_iter().chain([id4]).zip(data.iter().cloned()));
    });
    w.flush().unwrap();
    assert_eq!(m.fired(Switch::HoldWrites), 1);
    let r = Reader::open_all(&s).unwrap();
    pairs(&r, &put);
    r.close().unwrap();
}

#[test]
fn a_third_full_pack_waits_for_a_slot() {
    let m = Arc::new(MemShared::new());
    let mut s = store(
        &m,
        Tuning {
            pack_objects: 1,
            seals_in_flight: 2,
            ..Tuning::default()
        },
    );
    // The clock does not move: the slot wait of a put shows on it.
    let manual = ManualClock::new();
    s.clock = manual.clone();
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 10, OBJECT)).collect();
    let third = AtomicBool::new(false);
    m.hold_writes(true);
    std::thread::scope(|sc| {
        // Each put after the first fills a pack, and the upload waits.
        sc.spawn(|| {
            w.put(&data[0]).unwrap();
            w.put(&data[1]).unwrap();
        });
        wait_held(&m, 1);
        sc.spawn(|| {
            w.put(&data[2]).unwrap();
        });
        wait_held(&m, 2);
        sc.spawn(|| {
            w.put(&data[3]).unwrap();
            third.store(true, Ordering::SeqCst);
        });
        // The third put waits for a slot on the store clock.
        until(&|| format!("no put waits for a slot; held writes: {}", m.held_writes()), || {
            manual.next_deadline().is_some()
        });
        assert!(!third.load(Ordering::SeqCst), "no slot was free");
        assert_eq!(m.held_writes(), 2, "only two uploads run");
        m.hold_writes(false);
    });
    assert!(third.load(Ordering::SeqCst));
    w.flush().unwrap();
    let r = Reader::open_all(&s).unwrap();
    for d in &data {
        let id = storage_engine::object_id(d);
        assert_eq!(&r.get(&id).unwrap(), d);
    }
    r.close().unwrap();
}

#[test]
fn a_failed_upload_keeps_the_objects_and_flush_retries() {
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            pack_objects: 2,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 20, OBJECT)).collect();
    let ids: Vec<ObjectId> = data[..2].iter().map(|d| w.put(d).unwrap()).collect();
    m.fail_next_writes(1);
    let failed = w.put(&data[2]);
    assert!(matches!(failed, Err(Error::Store(_))), "{failed:?}");
    assert!(m.fired(Switch::FailWrites) > 0);
    assert!(packs_of(&m).is_empty(), "nothing is durable yet");
    for (id, d) in ids.iter().zip(&data) {
        assert_eq!(&w.get(id).unwrap(), d, "from RAM");
    }
    let id3 = storage_engine::object_id(&data[2]);
    assert_eq!(w.get(&id3).unwrap(), data[2]);
    w.put(&data[3]).unwrap();
    w.flush().unwrap();
    assert_eq!(packs_of(&m).len(), 2, "the failed pack and the open one");
    let r = Reader::open_all(&s).unwrap();
    for d in &data {
        assert_eq!(&r.get(&storage_engine::object_id(d)).unwrap(), d);
    }
    r.close().unwrap();
}

#[test]
fn a_failed_pack_does_not_block_the_next_put() {
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            pack_objects: 1,
            seals_in_flight: 1,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..3).map(|n| noise(n + 30, OBJECT)).collect();
    w.put(&data[0]).unwrap();
    m.fail_next_writes(1);
    assert!(w.put(&data[1]).is_err());
    // The only slot holds the failed pack: this put sends it again.
    w.put(&data[2]).unwrap();
    assert_eq!(packs_of(&m).len(), 2);
    w.flush().unwrap();
    let r = Reader::open_all(&s).unwrap();
    for d in &data {
        assert_eq!(&r.get(&storage_engine::object_id(d)).unwrap(), d);
    }
    r.close().unwrap();
}

#[test]
fn no_partial_pack_after_a_drop() {
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            pack_objects: 1,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    m.hold_writes(true);
    std::thread::scope(|sc| {
        let up = sc.spawn(|| {
            w.put(&noise(40, OBJECT)).unwrap();
            w.put(&noise(41, OBJECT))
        });
        wait_held(&m, 1);
        // The process dies while the upload is in flight.
        m.crash();
        assert!(up.join().unwrap().is_err());
    });
    drop(w);
    m.hold_writes(false);
    assert!(packs_of(&m).is_empty(), "only whole packs are listed");
    let r = Reader::open_all(&s).unwrap();
    assert!(matches!(
        r.get(&storage_engine::object_id(&noise(40, OBJECT))),
        Err(Error::Missing(_))
    ));
}

/// Text that zstd packs better at a high level.
fn text(n: u64, len: usize) -> Vec<u8> {
    let words: Vec<String> = (0..300)
        .map(|i| format!("w{}x{}", i * 7919 % 1013, i))
        .collect();
    let mut x = n | 1;
    let mut out = Vec::new();
    while out.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.extend_from_slice(words[(x % 300) as usize].as_bytes());
        out.push(b' ');
    }
    out
}

fn written(level: i32) -> (u64, Vec<(ObjectId, Vec<u8>)>) {
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            zstd_level: level,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    let put: Vec<(ObjectId, Vec<u8>)> = (0..8)
        .map(|n| {
            let d = text(n, 40_000);
            (w.put(&d).unwrap(), d)
        })
        .collect();
    w.flush().unwrap();
    let total = packs_of(&m).iter().map(|p| p.len).sum();
    let r = Reader::open_all(&s).unwrap();
    pairs(&r, &put);
    r.close().unwrap();
    (total, put)
}

#[test]
fn zstd_level_is_a_tuning_value() {
    let (low, a) = written(1);
    let (high, b) = written(19);
    assert_eq!(a, b, "the same objects");
    assert!(high < low, "level 19 gave {high} bytes, level 1 gave {low}");
}

#[test]
fn a_zstd_level_that_zstd_does_not_know_is_refused() {
    let m = Arc::new(MemShared::new());
    let s = store(
        &m,
        Tuning {
            zstd_level: 1000,
            ..Tuning::default()
        },
    );
    let w = branch(&s);
    assert!(matches!(w.put(b"abc"), Err(Error::BadInput(_))));
}

/// A put that needs a slot, when every slot waits in the backend, gives
/// `Busy` after `slot_wait`. Nothing is lost: the writer works, and the same
/// put works after the uploads end. The store runs on a `ManualClock`: the
/// wait is virtual time, and the limit of the drive is the upper check.
#[test]
fn a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy() {
    let _dog = watchdog("a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy", LIMIT);
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_millis(100);
    let mut s = store(&m, Tuning { pack_objects: 2, seals_in_flight: 2, slot_wait: wait, ..Tuning::default() });
    let manual = ManualClock::new();
    s.clock = manual.clone();
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..7).map(|n| noise(n, OBJECT)).collect();
    m.hold_writes(true);
    std::thread::scope(|sc| {
        // The third put fills pack 1: its upload waits in the backend.
        let a = sc.spawn(|| data[..3].iter().for_each(|d| {
            w.put(d).unwrap();
        }));
        wait_held(&m, 1);
        // Two more puts fill pack 2: the second slot is taken too.
        let b = sc.spawn(|| data[3..5].iter().for_each(|d| {
            w.put(d).unwrap();
        }));
        wait_held(&m, 2);
        w.put(&data[5]).unwrap();
        let start = manual.now();
        let step = Duration::from_millis(10);
        // A drive can pass a deadline by up to one step: the limit is
        // `slot_wait` and a few steps.
        let err = manual.drive(step, wait + 5 * step, || w.put(&data[6])).unwrap_err();
        assert!(matches!(err, Error::Busy(d) if d == wait), "{err:?}");
        let waited = manual.now() - start;
        assert!(waited >= wait, "the clock moved {waited:?}");
        m.hold_writes(false);
        a.join().unwrap();
        b.join().unwrap();
    });
    let id = w.put(&data[6]).unwrap();
    assert_eq!(w.get(&id).unwrap(), data[6]);
    w.flush().unwrap();
    for d in &data {
        assert_eq!(&w.get(&storage_engine::object_id(d)).unwrap(), d);
    }
}

/// The slot wait reads the store clock: on a `ManualClock` store, a put that
/// waits for a slot gives `Busy` when the test moves the clock past
/// `slot_wait`, with no real wait. The held uploads never end.
#[test]
fn a_slot_wait_ends_on_the_store_clock() {
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_secs(600);
    let mut s = store(&m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_wait: wait, ..Tuning::default() });
    let manual = ManualClock::new();
    s.clock = manual.clone();
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 50, OBJECT)).collect();
    m.hold_writes(true);
    std::thread::scope(|sc| {
        // Each put after the first fills a pack, and its upload waits.
        let a = sc.spawn(|| {
            w.put(&data[0]).unwrap();
            w.put(&data[1]).unwrap();
        });
        wait_held(&m, 1);
        let b = sc.spawn(|| {
            w.put(&data[2]).unwrap();
        });
        wait_held(&m, 2);
        let start = manual.now();
        let step = Duration::from_secs(60);
        let got = manual.drive(step, Duration::from_secs(1200), || w.put(&data[3]));
        assert!(matches!(got, Err(Error::Busy(d)) if d == wait), "{got:?}");
        assert!(manual.now() - start >= wait, "the clock moved {:?}", manual.now() - start);
        assert_eq!(m.held_writes(), 2, "the held uploads did not end");
        m.hold_writes(false);
        a.join().unwrap();
        b.join().unwrap();
    });
    w.flush().unwrap();
}

/// A store clock for a test: it passes each call to a `ManualClock`, and keeps
/// each time that each thread read.
struct Spy {
    clock: Arc<ManualClock>,
    reads: std::sync::Mutex<std::collections::HashMap<std::thread::ThreadId, Vec<Duration>>>,
    sliced: std::sync::Mutex<std::collections::HashSet<std::thread::ThreadId>>,
}

impl Spy {
    fn new(clock: Arc<ManualClock>) -> Arc<Spy> {
        Arc::new(Spy { clock, reads: Default::default(), sliced: Default::default() })
    }

    /// The first time at or after `t` that `id` read, if there is one.
    fn first_read_from(&self, id: std::thread::ThreadId, t: Duration) -> Option<Duration> {
        self.reads.lock().unwrap().get(&id)?.iter().copied().find(|r| *r >= t)
    }

    /// True when `id` has waited in slices.
    fn has_sliced(&self, id: std::thread::ThreadId) -> bool {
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
        got
    }

    fn wait_ends(&self, s: InScope) {
        self.clock.wait_ends(s);
    }

    fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
        self.clock.track(name)
    }
}

/// #431: a put that waits for a slot on a thread with no track (a request of
/// a mount) reads the clock at its deadline before the clock goes on, also
/// when the OS runs the thread late. One advance goes past the deadline.
#[test]
fn a_put_that_waits_for_a_slot_reads_its_deadline_before_the_clock_goes_on() {
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_secs(600);
    let mut s = store(&m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_wait: wait, ..Tuning::default() });
    let manual = ManualClock::new();
    let spy = Spy::new(manual.clone());
    s.clock = spy.clone();
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 70, OBJECT)).collect();
    m.hold_writes(true);
    std::thread::scope(|sc| {
        // Each put after the first fills a pack, and its upload waits.
        let a = sc.spawn(|| {
            w.put(&data[0]).unwrap();
            w.put(&data[1]).unwrap();
        });
        wait_held(&m, 1);
        let b = sc.spawn(|| {
            w.put(&data[2]).unwrap();
        });
        wait_held(&m, 2);
        let deadline = manual.now() + wait;
        let c = sc.spawn(|| w.put(&data[3]));
        let id = c.thread().id();
        until(&|| "the put does not wait for a slot".to_string(), || spy.has_sliced(id));
        manual.advance(wait * 2);
        let got = c.join().unwrap();
        assert!(matches!(got, Err(Error::Busy(d)) if d == wait), "{got:?}");
        assert_eq!(spy.first_read_from(id, deadline), Some(deadline), "the clock went on before the put read its deadline");
        m.hold_writes(false);
        a.join().unwrap();
        b.join().unwrap();
    });
    w.flush().unwrap();
}
