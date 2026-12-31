//! A full pack uploads with no writer lock held, and at most
//! `seals_in_flight` packs upload at the same time.

use object_core::hash::{Blake3_256, ObjectHasher, Sha256};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use storage::mem_shared::{MemShared, Switch};
use storage::{ErrorKind, PackName, SharedPacks, StoreError};
use storage_engine::conformance::node;
use storage_engine::{
    BusySnapshot, Clock, Error, InScope, ManualClock, ObjectId, Reader, Store, Tuning, Writer, key_of,
    read_table,
};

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

/// Calls `f` until it gives an error (see [`until`]), and returns that error.
fn until_err<T>(f: &dyn Fn() -> Result<T, Error>) -> Error {
    let mut got = None;
    until(&|| "no call gave the error".to_string(), || match f() {
        Ok(_) => false,
        Err(e) => {
            got = Some(e);
            true
        }
    });
    got.unwrap()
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
        // real time: watchdog: a hang guard, not a check of how long a call takes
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

/// A put that needs a slot, when every slot waits in the backend and no
/// upload of the store ends, gives `Busy` at the stall limit
/// (`slot_stall`). Nothing is lost: the writer works, and the same put works
/// after the uploads end. The store runs on a `ManualClock`: the wait is
/// virtual time, and the limit of the drive is the upper check.
#[test]
fn a_put_waits_for_a_slot_until_the_stall_limit_and_then_gives_busy() {
    let _dog = watchdog("a_put_waits_for_a_slot_until_the_stall_limit_and_then_gives_busy", LIMIT);
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_millis(100);
    let mut s = store(&m, Tuning { pack_objects: 2, seals_in_flight: 2, slot_stall: wait, ..Tuning::default() });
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
        // EVID-01: no busy source has counted yet.
        assert_eq!(s.busy.snapshot(), BusySnapshot::default());
        let start = manual.now();
        let step = Duration::from_millis(10);
        // A drive can pass a deadline by up to one step: the limit is
        // `slot_stall` and a few steps.
        let err = manual.drive(step, wait + 5 * step, || w.put(&data[6])).unwrap_err();
        assert!(matches!(err, Error::Busy(d) if d == wait), "{err:?}");
        // One `Busy` from a full set of slots counts once, in `busy.slot_wait` only.
        assert_eq!(s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
        let waited = manual.now() - start;
        assert!(waited >= wait, "the clock moved {waited:?}");
        m.hold_writes(false);
        a.join().unwrap();
        b.join().unwrap();
    });
    let id = w.put(&data[6]).unwrap();
    assert_eq!(w.get(&id).unwrap(), data[6]);
    // The put that works after the uploads end adds nothing.
    assert_eq!(s.busy.snapshot().slot_wait, 1);
    w.flush().unwrap();
    for d in &data {
        assert_eq!(&w.get(&storage_engine::object_id(d)).unwrap(), d);
    }
}

/// Another writer of the store (`b`) puts a small object and flushes it: its
/// small pack passes a [`LargeGate`] (it is not above 1000 bytes), so one
/// upload of the store ends and `Store::progress` moves.
fn store_progress(s: &Store, b: &Writer, n: u64) {
    let before = s.progress.load(Ordering::Acquire);
    b.put(&noise(n, 50)).unwrap();
    b.flush().unwrap();
    assert!(s.progress.load(Ordering::Acquire) > before, "the upload of the other writer did not end");
}

/// A writer that waits for slots ([`storage_engine::Writer::wait_for_slots`],
/// a seed) waits while uploads of the store end: an upload of another writer
/// ends between the steps of the clock, the clock moves far past the stall
/// limit, and the put gets no `Busy`. The wait is on the store clock. When
/// no upload ends, the put gives `Busy` at the stall limit, and after the
/// uploads end the same put works.
#[test]
fn a_writer_that_waits_for_slots_waits_while_uploads_end_and_gives_busy_at_the_stall() {
    let _dog = watchdog("a_writer_that_waits_for_slots_waits_while_uploads_end_and_gives_busy_at_the_stall", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let wait = Duration::from_secs(10);
    // The packs of `w` (one object of 1500 bytes) are above 1000 bytes: the
    // gate holds them. The small packs of `b` pass.
    let (mut s, manual) = gated_store(&gate, &m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: wait, ..Tuning::default() });
    let spy = Spy::new(manual.clone());
    s.clock = spy.clone();
    let w = branch(&s);
    let b = Writer::open_branch(&s, "other", &mut |_, _| Ok(())).unwrap();
    w.wait_for_slots();
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 70, OBJECT)).collect();
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        // Each put after the first fills a pack, and its upload waits.
        let a = sc.spawn(|| {
            w.put(&data[0]).unwrap();
            w.put(&data[1]).unwrap();
        });
        gate.wait_parked(1);
        let h = sc.spawn(|| {
            w.put(&data[2]).unwrap();
        });
        gate.wait_parked(2);
        // Both slots are taken: this put waits for one.
        let c = sc.spawn(|| w.put(&data[3]));
        let id = c.thread().id();
        until(&|| "the put does not wait on the clock".to_string(), || spy.has_sliced(id));
        // An upload of the store ends before each step of 9 s: 90 s in all.
        // Do not advance the clock until the waiter has observed the upload.
        // Otherwise an OS scheduling delay can postpone the start of its
        // stall interval until after the test's last advance.
        for n in 0..10 {
            store_progress(&s, &b, 700 + n);
            spy.wait_for_fresh_slices(id);
            manual.advance(wait - Duration::from_secs(1));
        }
        assert!(!c.is_finished(), "the put gave up while uploads of the store ended");
        // Publish one final upload and let the waiter observe it at a known
        // virtual time. With both of its own slots still held, it must wait
        // just short of the deadline and give Busy at the deadline.
        store_progress(&s, &b, 710);
        let turns = spy.reads_of(id);
        spy.wait_for_fresh_slices(id);
        assert!(spy.reads_of(id) > turns, "the put ran no turn after the last upload end");
        let last = manual.now();
        manual.advance(wait - Duration::from_secs(1));
        spy.wait_for_fresh_slices(id);
        assert!(!c.is_finished(), "the put gave up before the stall limit");
        manual.advance(Duration::from_secs(1));
        until(&|| "the put did not give Busy at the stall limit".to_string(), || c.is_finished());
        let got = c.join().unwrap();
        assert!(matches!(got, Err(Error::Busy(d)) if d == wait), "{got:?}");
        assert_eq!(spy.first_read_from(id, last + wait), Some(last + wait), "the put did not read its stall deadline");
        assert_eq!(s.busy.snapshot(), BusySnapshot { slot_wait: 1, ..BusySnapshot::default() });
        assert_eq!(gate.parked(), 2, "the held uploads did not end");
        gate.hold(false);
        a.join().unwrap();
        h.join().unwrap();
    });
    let got = w.put(&data[3]).unwrap();
    assert_eq!(w.get(&got).unwrap(), data[3]);
    w.flush().unwrap();
}

/// The slot wait reads the store clock: on a `ManualClock` store, a put that
/// waits for a slot gives `Busy` when the test moves the clock past
/// `slot_stall`, with no real wait. The held uploads never end.
#[test]
fn a_slot_wait_ends_on_the_store_clock() {
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_secs(600);
    let mut s = store(&m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: wait, ..Tuning::default() });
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
    sliced: std::sync::Mutex<std::collections::HashMap<std::thread::ThreadId, usize>>,
}

impl Spy {
    fn new(clock: Arc<ManualClock>) -> Arc<Spy> {
        Arc::new(Spy { clock, reads: Default::default(), sliced: Default::default() })
    }

    /// The first time at or after `t` that `id` read, if there is one.
    fn first_read_from(&self, id: std::thread::ThreadId, t: Duration) -> Option<Duration> {
        self.reads.lock().unwrap().get(&id)?.iter().copied().find(|r| *r >= t)
    }

    /// The number of slice registrations by `id`.
    fn slice_count(&self, id: std::thread::ThreadId) -> usize {
        self.sliced.lock().unwrap().get(&id).copied().unwrap_or(0)
    }

    /// True when `id` has waited in slices.
    fn has_sliced(&self, id: std::thread::ThreadId) -> bool {
        self.slice_count(id) != 0
    }

    /// Wait for a full new wait-loop turn, without moving the manual clock.
    /// One registration may still belong to a turn that sampled progress
    /// before the caller published it. Two guarantee a subsequent turn.
    fn wait_for_fresh_slices(&self, id: std::thread::ThreadId) {
        let before = self.slice_count(id);
        until(&|| format!("the waiter did not register two new slices (before {before}, now {})", self.slice_count(id)), || {
            self.slice_count(id) >= before + 2
        });
    }

    /// The clock reads of `id` so far (each turn of a wait reads the clock).
    fn reads_of(&self, id: std::thread::ThreadId) -> usize {
        self.reads.lock().unwrap().get(&id).map_or(0, Vec::len)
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
        *self.sliced.lock().unwrap().entry(std::thread::current().id()).or_default() += 1;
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
    let mut s = store(&m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: wait, ..Tuning::default() });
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

/// The real time after which the watchdog of a tail test aborts the process.
const TAIL_LIMIT: Duration = Duration::from_secs(60);

/// A store on `packs` and `m`, with a `ManualClock`.
fn manual_store(
    packs: Arc<dyn SharedPacks>,
    m: &Arc<MemShared>,
    hasher: &'static dyn ObjectHasher,
) -> (Store, Arc<ManualClock>) {
    let mut s = Store::new(packs, m.clone(), std::env::temp_dir());
    s.hasher = hasher;
    let manual = ManualClock::new();
    s.clock = manual.clone();
    (s, manual)
}

/// All bytes of a pack.
fn bytes_of(m: &MemShared, name: PackName) -> Vec<u8> {
    let mut buf = vec![0; name.len as usize];
    assert_eq!(m.read(name, 0, &mut buf).unwrap(), buf.len());
    buf
}

/// The packs of one writer: the writer of a pack is in its tail.
fn packs_of_writer(m: &MemShared, w: &Writer) -> Vec<PackName> {
    let mine = |p: &PackName| read_table(m, *p).is_ok_and(|t| t.origin.writer == w.id());
    packs_of(m).into_iter().filter(mine).collect()
}

/// D-16: the table read gives the writer and the number of a pack from its
/// tail, with all objects of the pack.
#[test]
fn the_tail_names_the_writer_and_the_number() {
    let _dog = watchdog("the_tail_names_the_writer_and_the_number", TAIL_LIMIT);
    let m = Arc::new(MemShared::new());
    let (s, _clock) = manual_store(m.clone(), &m, &Blake3_256);
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..10).map(|n| noise(n + 70, OBJECT)).collect();
    let ids: BTreeSet<ObjectId> = data.iter().map(|d| w.put(d).unwrap()).collect();
    w.flush().unwrap();
    let packs = packs_of_writer(&m, &w);
    assert_eq!(packs.len(), 1, "{packs:?}");
    let t = read_table(&*m, packs[0]).unwrap();
    assert_eq!(t.origin.writer, w.id());
    assert_eq!(packs[0].key.0, key_of(s.hasher, &bytes_of(&m, packs[0])).0, "the key is the hash");
    let got: BTreeSet<ObjectId> = t.entries.iter().map(|(id, _)| *id).collect();
    assert_eq!(got, ids);
    assert_eq!(t.entries.len(), 10);
}

/// D-16: two writers that seal the same objects in the same order make two
/// packs with the same data and table, but another origin, so another key.
/// The key is the hash of the store over all bytes of the pack.
#[test]
fn equal_objects_of_two_writers_get_two_keys() {
    let _dog = watchdog("equal_objects_of_two_writers_get_two_keys", TAIL_LIMIT);
    let hashers: [&'static dyn ObjectHasher; 2] = [&Blake3_256, &Sha256];
    for hasher in hashers {
        let m = Arc::new(MemShared::new());
        let (s, _clock) = manual_store(m.clone(), &m, hasher);
        // Both writers are open before a pack is there, so no put is a hit.
        let a = Writer::open_branch(&s, "a", &mut |_, _| Ok(())).unwrap();
        let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
        let data: Vec<Vec<u8>> = (0..5).map(|n| noise(n + 90, OBJECT)).collect();
        for w in [&a, &b] {
            for d in &data {
                w.put(d).unwrap();
            }
            w.flush().unwrap();
        }
        let (pa, pb) = (packs_of_writer(&m, &a), packs_of_writer(&m, &b));
        assert_eq!((pa.len(), pb.len()), (1, 1), "{pa:?} {pb:?}");
        let (ta, tb) = (read_table(&*m, pa[0]).unwrap(), read_table(&*m, pb[0]).unwrap());
        assert_eq!(ta.entries, tb.entries, "the same table");
        assert_ne!(ta.origin, tb.origin);
        assert_eq!(ta.origin.writer, a.id());
        assert_eq!(tb.origin.writer, b.id());
        let (ba, bb) = (bytes_of(&m, pa[0]), bytes_of(&m, pb[0]));
        let data_len = ta.entries.iter().map(|(_, l)| l.end()).max().unwrap() as usize;
        assert_eq!(ba[..data_len], bb[..data_len], "the same data");
        let (ka, kb) = (key_of(hasher, &ba), key_of(hasher, &bb));
        assert_ne!(ka, kb, "{}", hasher.name());
        assert_eq!(ka, s.object_id(&ba), "the key is the store hash of the pack");
        assert_eq!(kb, s.object_id(&bb));
        assert_eq!(ka.tag(), hasher.tag());
    }
}

/// A pack backend that stores the first pack write and loses its answer: the
/// writer gets Ambiguous for a pack that is there.
struct LoseFirstAnswer {
    m: Arc<MemShared>,
    lost: AtomicBool,
}

impl SharedPacks for LoseFirstAnswer {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }

    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        self.m.write(name, data)?;
        if self.lost.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        Err(StoreError::with(ErrorKind::Ambiguous, "write", "the answer is lost"))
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
        storage::SharedPacks::snap_write(&*self.m, name, from)
    }
    fn snap_read(&self, name: storage::SnapName, off: u64, buf: &mut [u8]) -> storage::Result<usize> {
        storage::SharedPacks::snap_read(&*self.m, name, off, buf)
    }
    fn snap_each(&self, f: &mut dyn FnMut(storage::SnapName) -> storage::Result<()>) -> storage::Result<()> {
        storage::SharedPacks::snap_each(&*self.m, f)
    }
    fn snap_remove(&self, names: &[storage::SnapName]) -> storage::Result<()> {
        storage::SharedPacks::snap_remove(&*self.m, names)
    }
}

/// D-16: after an unclear answer the writer writes the pack again under a
/// new number, so with another tail and another key. The flush gives Ok.
#[test]
fn a_retry_gets_a_new_key() {
    let _dog = watchdog("a_retry_gets_a_new_key", TAIL_LIMIT);
    let m = Arc::new(MemShared::new());
    let lose = Arc::new(LoseFirstAnswer {
        m: m.clone(),
        lost: AtomicBool::new(false),
    });
    let (s, clock) = manual_store(lose.clone(), &m, &Blake3_256);
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 110, OBJECT)).collect();
    for d in &data {
        w.put(d).unwrap();
    }
    // The retry waits on the store clock.
    let step = Duration::from_millis(20);
    clock.drive(step, Duration::from_secs(10), || w.flush()).unwrap();
    assert!(lose.lost.load(Ordering::SeqCst), "the first answer was lost");
    let packs = packs_of_writer(&m, &w);
    assert_eq!(packs.len(), 2, "the lost one and the retry: {packs:?}");
    let (t0, t1) = (read_table(&*m, packs[0]).unwrap(), read_table(&*m, packs[1]).unwrap());
    assert_eq!(t0.entries, t1.entries, "the same objects");
    assert_ne!(t0.origin.num, t1.origin.num, "a new number");
    for (p, t) in [(packs[0], &t0), (packs[1], &t1)] {
        assert_eq!(t.origin.writer, w.id());
        assert_eq!(p.key.0, key_of(s.hasher, &bytes_of(&m, p)).0, "the key is the hash");
    }
    let keys: BTreeSet<ObjectId> = packs.iter().map(|p| key_of(s.hasher, &bytes_of(&m, *p))).collect();
    assert_eq!(keys.len(), 2, "a new key");
}

// ── Large one-entry packs have their own slots (BOPEN-05) ─────────────────────

/// A large object: the raw size is at `large_object_min` or more.
const LARGE: usize = 1500;
/// An ordinary object: between `small_object_max` and `large_object_min`.
const MIDDLE: usize = 500;

/// The classes of the tests below: a put of `LARGE` bytes is one large pack
/// of its own; a put of `MIDDLE` bytes goes to an ordinary pack of one entry.
fn class_tuning(large_slots: usize) -> Tuning {
    Tuning {
        small_object_max: 100,
        large_object_min: 1000,
        pack_objects: 1,
        seals_in_flight: 2,
        large_seals_in_flight: Some(large_slots),
        // The thread of the put uploads: the tests of plan 57-02 are of that
        // path. `background_tuning` turns the upload threads on.
        background_uploads: false,
        ..Tuning::default()
    }
}

/// A backend that parks the write of a large pack (a pack of more than 1000
/// bytes) while `hold` is on, and passes each other call at once. So a test
/// sees the large uploads that are in flight, and an ordinary pack that is
/// durable at the same time.
struct LargeGate {
    m: Arc<MemShared>,
    /// `(hold, parked)`.
    state: std::sync::Mutex<(bool, usize)>,
    cv: std::sync::Condvar,
    /// The next write of a large pack fails with an error that is not
    /// unclear (so no retry on the store clock), and stores nothing.
    fail: AtomicBool,
    /// The next this many writes of a large pack on an upload thread of the
    /// writer panic (after the lock of this count is let go).
    panics: std::sync::Mutex<u32>,
    /// `(now, peak)`: the bytes of the large pack writes that run now
    /// (parked or not), and the most of them at one time.
    flying: std::sync::Mutex<(u64, u64)>,
}

impl LargeGate {
    fn new(m: &Arc<MemShared>) -> Arc<LargeGate> {
        Arc::new(LargeGate {
            m: m.clone(),
            state: std::sync::Mutex::new((false, 0)),
            cv: std::sync::Condvar::new(),
            fail: AtomicBool::new(false),
            panics: std::sync::Mutex::new(0),
            flying: std::sync::Mutex::new((0, 0)),
        })
    }

    /// The most bytes of large pack writes that ran at one time.
    fn peak_bytes(&self) -> u64 {
        self.flying.lock().unwrap().1
    }

    fn fly(&self, add: u64, start: bool) {
        let mut f = self.flying.lock().unwrap();
        if start {
            f.0 += add;
            f.1 = f.1.max(f.0);
        } else {
            f.0 -= add;
        }
    }

    fn hold(&self, on: bool) {
        self.state.lock().unwrap().0 = on;
        self.cv.notify_all();
    }

    fn parked(&self) -> usize {
        self.state.lock().unwrap().1
    }

    /// Lets the parked writes go when it drops, also when the test panics (a
    /// failed check must not leave a thread parked: the scope would wait for it).
    fn releasing(&self) -> Releasing<'_> {
        Releasing(self)
    }

    fn wait_parked(&self, n: usize) {
        until(&|| format!("parked large writes: {}, wanted {n}", self.parked()), || self.parked() == n);
    }
}

struct Releasing<'a>(&'a LargeGate);

impl Drop for Releasing<'_> {
    fn drop(&mut self) {
        self.0.hold(false);
    }
}

impl SharedPacks for LargeGate {
    fn max_pack(&self) -> u64 {
        self.m.max_pack()
    }
    fn write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        if name.len <= 1000 {
            return self.m.write(name, data);
        }
        let upload_thread = std::thread::current().name() == Some("slicefs-upload");
        let panic_now = upload_thread && {
            let mut left = self.panics.lock().unwrap();
            let now = *left > 0;
            *left -= u32::from(now);
            now
        };
        if panic_now {
            panic!("the gate panics in this upload (a test of WR-01)");
        }
        self.fly(name.len, true);
        let r = self.large_write(name, data);
        self.fly(name.len, false);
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

impl LargeGate {
    /// The write of a large pack: parked while `hold` is on.
    fn large_write(&self, name: PackName, data: &[u8]) -> storage::Result<()> {
        {
            let mut g = self.state.lock().unwrap();
            if g.0 {
                g.1 += 1;
                while g.0 {
                    g = self.cv.wait(g).unwrap();
                }
                g.1 -= 1;
            }
            if self.fail.swap(false, Ordering::SeqCst) {
                return Err(StoreError::with(ErrorKind::NoSpace, "write", "the gate fails this write"));
            }
        }
        self.m.write(name, data)
    }
}

/// A store on the gate, on a manual clock.
fn gated_store(gate: &Arc<LargeGate>, m: &Arc<MemShared>, t: Tuning) -> (Store, Arc<ManualClock>) {
    let mut s = Store::new(gate.clone(), m.clone(), std::env::temp_dir());
    s.t = t;
    let manual = ManualClock::new();
    s.clock = manual.clone();
    (s, manual)
}

/// With `large_seals_in_flight` = 3, three threads upload a large object at
/// the same time, and a fourth large put waits for a slot. An ordinary pack
/// seals and becomes durable while the three large slots are full, and its
/// put does not wait. The wait is on the store clock, which does not move.
#[test]
fn large_packs_upload_in_their_own_slots() {
    let _dog = watchdog("large_packs_upload_in_their_own_slots", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, manual) = gated_store(&gate, &m, class_tuning(3));
    let w = branch(&s);
    let large: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 200, LARGE)).collect();
    let middle: Vec<Vec<u8>> = (0..2).map(|n| noise(n + 210, MIDDLE)).collect();
    let fourth = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        for d in &large[..3] {
            let w = &w;
            sc.spawn(move || {
                w.put(d).unwrap();
            });
        }
        gate.wait_parked(3);
        assert_eq!(w.slot_waits(), 0, "three slots, three uploads: no wait");
        // The ordinary pack: the second put seals the first one, which is
        // durable at once, while three large uploads are parked.
        w.put(&middle[0]).unwrap();
        w.put(&middle[1]).unwrap();
        until(&|| format!("packs: {:?}", packs_of(&m).len()), || packs_of(&m).len() == 1);
        assert_eq!(gate.parked(), 3);
        assert_eq!(w.slot_waits(), 0, "an ordinary pack does not wait for a large slot");
        // The fourth large put waits.
        sc.spawn(|| {
            w.put(&large[3]).unwrap();
            fourth.store(true, Ordering::SeqCst);
        });
        until(&|| "the fourth large put does not wait".to_string(), || manual.next_deadline().is_some());
        assert!(w.slot_waits() >= 1, "slot_waits {}", w.slot_waits());
        assert!(!fourth.load(Ordering::SeqCst), "no large slot was free");
        assert_eq!(gate.parked(), 3, "only three large uploads run");
        gate.hold(false);
    });
    assert!(fourth.load(Ordering::SeqCst));
    w.flush().unwrap();
    for d in large.iter().chain(&middle) {
        assert_eq!(&w.get(&storage_engine::object_id(d)).unwrap(), d);
    }
    let r = Reader::open_all(&s).unwrap();
    for d in large.iter().chain(&middle) {
        assert_eq!(&r.get(&storage_engine::object_id(d)).unwrap(), d);
    }
    r.close().unwrap();
}

/// `flush` seals the open ordinary pack although all large slots are full,
/// and it returns only when the large packs of other threads are durable too.
#[test]
fn flush_waits_for_large_and_ordinary_packs() {
    let _dog = watchdog("flush_waits_for_large_and_ordinary_packs", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, class_tuning(2));
    let w = branch(&s);
    let large: Vec<Vec<u8>> = (0..2).map(|n| noise(n + 220, LARGE)).collect();
    let middle = noise(230, MIDDLE);
    let flushed = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        for d in &large {
            let w = &w;
            sc.spawn(move || {
                w.put(d).unwrap();
            });
        }
        gate.wait_parked(2);
        // One object in the open ordinary pack: the flush must seal it.
        w.put(&middle).unwrap();
        sc.spawn(|| {
            w.flush().unwrap();
            flushed.store(true, Ordering::SeqCst);
        });
        // The ordinary pack is durable: the flush went past the full large slots.
        until(&|| format!("packs: {}", packs_of(&m).len()), || packs_of(&m).len() == 1);
        assert!(!flushed.load(Ordering::SeqCst), "the large packs are not durable yet");
        gate.hold(false);
    });
    assert!(flushed.load(Ordering::SeqCst));
    assert_eq!(packs_of(&m).len(), 3, "two large packs and one ordinary pack");
}

/// With background uploads off, a large put that finds the large slots full
/// and sees no upload of the store end gives `Busy` at the stall limit
/// (`slot_stall`), as a put of an ordinary pack does (T-57-06). With them
/// on, the rule is the same (see
/// `a_put_does_not_get_busy_from_the_background_uploads_of_other_threads`).
#[test]
fn a_large_put_gives_busy_at_the_stall_limit() {
    let _dog = watchdog("a_large_put_gives_busy_at_the_stall_limit", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let wait = Duration::from_millis(100);
    let (s, manual) = gated_store(&gate, &m, Tuning { slot_stall: wait, ..class_tuning(1) });
    let w = branch(&s);
    let large: Vec<Vec<u8>> = (0..2).map(|n| noise(n + 240, LARGE)).collect();
    gate.hold(true);
    let mut given_up = 0;
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        sc.spawn(|| {
            w.put(&large[0]).unwrap();
        });
        gate.wait_parked(1);
        let step = Duration::from_millis(10);
        let err = manual.drive(step, wait + 5 * step, || w.put(&large[1])).unwrap_err();
        given_up = s.progress.load(Ordering::Acquire);
        assert!(matches!(err, Error::Busy(d) if d == wait), "{err:?}");
        gate.hold(false);
    });
    // The #851 rule: the next put comes after the engine counted the end of
    // the held upload, not only after its write ended in the backend. Since
    // plan 71-18 a put in that gap starts in the state of the give-up above
    // and gives `Busy` at once.
    until(&|| "the engine did not count the end of the held upload".to_string(), || s.progress.load(Ordering::Acquire) > given_up);
    let id = w.put(&large[1]).unwrap();
    assert_eq!(w.get(&id).unwrap(), large[1]);
    w.flush().unwrap();
}

/// A store with no large slot is refused, as a bad tuning.
#[test]
fn zero_large_slots_is_a_bad_tuning() {
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning { large_seals_in_flight: Some(0), ..Tuning::default() });
    let w = branch(&s);
    assert!(matches!(w.put(b"x"), Err(Error::BadInput(_))));
}

/// WR-01 of the Phase 70 review: a stall limit of 0 is a bad tuning. With
/// it, each put that waits for a slot would give `Busy` at its first turn.
/// The engine sets no upper limit: a seed may wait for hours (the bound of a
/// mount is checked at the start of the mount, in `slicefs`).
#[test]
fn a_stall_limit_of_zero_is_a_bad_tuning_and_a_long_one_is_not() {
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning { slot_stall: Duration::ZERO, ..Tuning::default() });
    let w = branch(&s);
    match w.put(b"x") {
        Err(Error::BadInput(why)) => assert!(why.contains("slot_stall is 0"), "{why}"),
        other => panic!("a stall limit of 0 gave {other:?}"),
    }
    let long = Duration::from_secs(7 * 3600);
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning { slot_stall: long, ..Tuning::default() });
    let w = branch(&s);
    let id = w.put(b"x").expect("a long stall limit is a good tuning");
    w.flush().unwrap();
    assert_eq!(w.get(&id).unwrap(), b"x");
}

// ── Background uploads of large packs (#709, plan 57-07) ─────────────────────

/// The classes of [`class_tuning`], with the upload threads of large packs on.
fn background_tuning(large_slots: usize) -> Tuning {
    Tuning { background_uploads: true, ..class_tuning(large_slots) }
}

/// A large put returns while the upload of its pack is parked: an upload
/// thread of the writer runs it. A get finds the object in the sealed pack,
/// and `flush` returns only after the upload ends.
#[test]
fn a_large_put_returns_before_its_upload_ends() {
    let _dog = watchdog("a_large_put_returns_before_its_upload_ends", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let large = noise(300, LARGE);
    let flushed = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        // On the test thread: a put that waited for the parked upload would
        // never return, and the watchdog would fail the test.
        let id = w.put(&large).unwrap();
        gate.wait_parked(1);
        assert_eq!(w.upload_threads()(), 1, "one upload thread runs the upload");
        assert_eq!(w.get(&id).unwrap(), large, "the get reads the sealed pack");
        assert!(packs_of(&m).is_empty(), "the pack is not durable yet");
        sc.spawn(|| {
            w.flush().unwrap();
            flushed.store(true, Ordering::SeqCst);
        });
        // The flush waits for the parked upload.
        gate.wait_parked(1);
        assert!(!flushed.load(Ordering::SeqCst), "the large pack is not durable yet");
        gate.hold(false);
    });
    assert!(flushed.load(Ordering::SeqCst));
    assert_eq!(packs_of(&m).len(), 1, "the large pack is durable");
    let r = Reader::open_all(&s).unwrap();
    assert_eq!(r.get(&storage_engine::object_id(&large)).unwrap(), large);
    r.close().unwrap();
}

/// The large packs that are durable (more than 1000 bytes: see [`LargeGate`]).
fn large_packs(m: &MemShared) -> usize {
    packs_of(m).iter().filter(|p| p.len > 1000).count()
}

/// An upload thread fails: the next put gives the error once (#801), the
/// later puts do not, and the flush of the commit uploads the pack again.
#[test]
fn a_failed_background_upload_is_given_once_and_the_commit_uploads_again() {
    let _dog = watchdog("a_failed_background_upload_is_given_once_and_the_commit_uploads_again", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let large = noise(310, LARGE);
    let middle = noise(311, MIDDLE);
    gate.fail.store(true, Ordering::SeqCst);
    let id = w.put(&large).unwrap();
    // The upload thread fails: one put gives the error.
    let e = until_err(&|| w.put(&middle));
    assert!(matches!(&e, Error::Store(se) if se.kind == ErrorKind::NoSpace), "{e:?}");
    assert_eq!(w.get(&id).unwrap(), large, "the object stays in the sealed pack");
    assert_eq!(large_packs(&m), 0, "the failed write stored nothing");
    // The error was given: the later puts do not give it again.
    for n in 0..8 {
        w.put(&noise(320 + n, MIDDLE)).unwrap();
    }
    // The commit flushes: it uploads the failed pack again and names it.
    let c = w.commit(id, 0, b"").unwrap();
    assert_eq!(w.head().unwrap().mark, c.mark);
    assert_eq!(large_packs(&m), 1);
    let r = Reader::open_branch(&s, "b", false).unwrap();
    assert_eq!(r.get(&id).unwrap(), large);
    r.close().unwrap();
}

/// The first put or flush after the failure of an upload thread gives the
/// error; when that is a flush, a later flush uploads the pack again.
#[test]
fn a_failed_background_upload_is_given_by_the_flush_when_no_put_came() {
    let _dog = watchdog("a_failed_background_upload_is_given_by_the_flush_when_no_put_came", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let large = noise(330, LARGE);
    gate.fail.store(true, Ordering::SeqCst);
    let id = w.put(&large).unwrap();
    let e = w.flush().unwrap_err();
    assert!(matches!(&e, Error::Store(se) if se.kind == ErrorKind::NoSpace), "{e:?}");
    assert_eq!(large_packs(&m), 0);
    w.flush().unwrap();
    assert_eq!(large_packs(&m), 1);
    assert_eq!(w.get(&id).unwrap(), large);
}

/// WR-01 of the phase 57 review: a write that panics on an upload thread
/// ends its upload as a failed one. The pack is no longer busy, the flush
/// gives an error (it does not wait for ever), the next flush uploads the
/// pack again, and later large puts still find an upload thread. The commit
/// at the end names every pack.
#[test]
fn a_panic_in_an_upload_thread_gives_an_error_and_no_hang() {
    let _dog = watchdog("a_panic_in_an_upload_thread_gives_an_error_and_no_hang", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let threads = w.upload_threads();
    let large: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 390, LARGE)).collect();
    *gate.panics.lock().unwrap() = 2;
    let mut ids = Vec::new();
    for (n, d) in large[..2].iter().enumerate() {
        let p = w.progress();
        ids.push(w.put(d).unwrap());
        let e = w.flush().unwrap_err();
        assert!(matches!(&e, Error::Store(se) if se.kind == ErrorKind::Io), "{e:?}");
        assert_eq!(large_packs(&m), n, "the panicked write stored nothing");
        assert_eq!(w.progress(), p + 1, "the panicked upload is one end");
        assert_eq!(&w.get(&ids[n]).unwrap(), d, "the object stays in the sealed pack");
        // The error was given once: this flush uploads the pack itself.
        w.flush().unwrap();
        assert_eq!(large_packs(&m), n + 1);
        assert_eq!(w.progress(), p + 2, "the flush uploads the pack: one more end");
    }
    assert_eq!(*gate.panics.lock().unwrap(), 0, "both panics ran");
    // Two uploads panicked; the slots of the upload threads are not lost.
    for d in &large[2..] {
        ids.push(w.put(d).unwrap());
    }
    w.flush().unwrap();
    assert_eq!(large_packs(&m), 4);
    assert!(threads() <= 2, "threads: {}", threads());
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|id| (*id, 0)).collect();
    let root = w.put_node(&node(&ids), &refs).unwrap();
    w.commit(root, 1, b"").unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    for (id, d) in ids.iter().zip(&large) {
        assert_eq!(&r.get(id).unwrap(), d);
    }
    r.close().unwrap();
}

/// With `large_seals_in_flight` = 2, five large puts of one thread: at most
/// two uploads are in the gate at once, the third put waits for a slot (on
/// the store clock, by the stall rule: the clock does not move here), at
/// most two upload threads live, and all five packs are durable after the
/// flush.
#[test]
fn background_uploads_keep_the_large_slot_bound() {
    let _dog = watchdog("background_uploads_keep_the_large_slot_bound", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let large: Vec<Vec<u8>> = (0..5).map(|n| noise(n + 320, LARGE)).collect();
    let done = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        sc.spawn(|| {
            for d in &large {
                w.put(d).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        gate.wait_parked(2);
        until(&|| "the third large put does not wait".to_string(), || w.slot_waits() >= 1);
        until(&|| "a wait for background uploads is not on the clock".to_string(), || manual.next_deadline().is_some());
        assert!(!done.load(Ordering::SeqCst), "no large slot was free");
        assert_eq!(gate.parked(), 2, "only two large uploads run");
        assert_eq!(w.upload_threads()(), 2, "two upload threads");
        gate.hold(false);
    });
    assert!(done.load(Ordering::SeqCst));
    w.flush().unwrap();
    assert_eq!(large_packs(&m), 5, "five large packs are durable");
    assert!(w.upload_threads()() <= 2);
    for d in &large {
        assert_eq!(&w.get(&storage_engine::object_id(d)).unwrap(), d);
    }
}

// ── Large slots from a byte budget (owner answer of 2026-12-19, #709) ────────

/// The classes of [`class_tuning`] with no slot override: the large slots come
/// from `budget / max_object` (at least 2). The upload threads are on.
fn budget_tuning(max_object: usize, budget: usize) -> Tuning {
    Tuning {
        max_object,
        large_seals_in_flight: None,
        large_seal_bytes_in_flight: budget,
        background_uploads: true,
        ..class_tuning(1)
    }
}

/// `count` large puts of `len` bytes from one thread while the gate holds
/// each large write. Gives the large writes parked when the putting thread
/// waits for a slot, and the upload threads at that time. All packs are
/// durable after the flush, and the putting thread waited (no slot was
/// free). The wait is on the store clock (the stall rule), which does not
/// move here.
fn held_puts(t: Tuning, count: u64, len: usize, slots: usize) -> (Arc<LargeGate>, usize, usize) {
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, manual) = gated_store(&gate, &m, t);
    let w = branch(&s);
    let large: Vec<Vec<u8>> = (0..count).map(|n| noise(n + 360, len)).collect();
    let done = AtomicBool::new(false);
    let (mut parked, mut threads) = (0, 0);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        sc.spawn(|| {
            for d in &large {
                w.put(d).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        gate.wait_parked(slots);
        until(&|| "the next large put does not wait".to_string(), || w.slot_waits() >= 1);
        until(&|| "a wait for background uploads is not on the clock".to_string(), || manual.next_deadline().is_some());
        assert!(!done.load(Ordering::SeqCst), "no large slot was free");
        (parked, threads) = (gate.parked(), w.upload_threads()());
        gate.hold(false);
    });
    assert!(done.load(Ordering::SeqCst));
    w.flush().unwrap();
    assert_eq!(large_packs(&m), count as usize, "each large pack is durable");
    assert!(w.upload_threads()() <= slots);
    for d in &large {
        assert_eq!(&w.get(&storage_engine::object_id(d)).unwrap(), d);
    }
    (gate, parked, threads)
}

/// With no override, a budget of 7000 bytes and objects of `max_object` =
/// 2000 bytes give 3 slots: 3 uploads at once, never more, and the object
/// bytes in flight (6000) stay in the budget. The pack bytes in flight stay
/// at most the budget plus 102 bytes (entry and tail) for each slot.
#[test]
fn the_large_bytes_in_flight_stay_in_the_budget() {
    let _dog = watchdog("the_large_bytes_in_flight_stay_in_the_budget", LIMIT);
    let (max_object, budget) = (2000, 7000);
    let t = budget_tuning(max_object, budget);
    assert_eq!(t.large_slots(), 3);
    let (gate, parked, threads) = held_puts(t, 6, max_object, 3);
    assert_eq!((parked, threads), (3, 3), "three uploads, three upload threads");
    assert!(3 * max_object <= budget, "the object bytes of the slots");
    let peak = gate.peak_bytes();
    assert!(peak > 2 * max_object as u64, "three packs flew at once: {peak}");
    assert!(peak <= (budget + 3 * 102) as u64, "the pack bytes in flight: {peak}");
}

/// A budget below two objects still gives 2 slots (the floor).
#[test]
fn a_small_budget_still_gives_two_large_slots() {
    let _dog = watchdog("a_small_budget_still_gives_two_large_slots", LIMIT);
    let t = budget_tuning(2000, 1000);
    assert_eq!(t.large_slots(), 2);
    let (_gate, parked, threads) = held_puts(t, 4, 2000, 2);
    assert_eq!((parked, threads), (2, 2));
}

/// An explicit `large_seals_in_flight` wins over the budget: the budget
/// gives 8 slots, the override 2, and only 2 uploads run at once.
#[test]
fn an_explicit_large_slot_count_wins_over_the_budget() {
    let _dog = watchdog("an_explicit_large_slot_count_wins_over_the_budget", LIMIT);
    let t = Tuning { large_seals_in_flight: Some(2), ..budget_tuning(2000, 16000) };
    assert_eq!(budget_tuning(2000, 16000).large_slots(), 8);
    assert_eq!(t.large_slots(), 2);
    let (gate, parked, threads) = held_puts(t, 4, 2000, 2);
    assert_eq!((parked, threads), (2, 2), "the override, not the budget");
    assert!(gate.peak_bytes() <= 2 * (2000 + 102));
}

/// Close waits for an upload that runs, and no upload thread is left after
/// it; a writer that drops with no close ends its threads too.
#[test]
fn close_and_drop_end_the_upload_threads() {
    let _dog = watchdog("close_and_drop_end_the_upload_threads", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let threads = w.upload_threads();
    let closed = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        w.put(&noise(330, LARGE)).unwrap();
        gate.wait_parked(1);
        assert_eq!(threads(), 1);
        let closed = &closed;
        sc.spawn(move || {
            w.close().unwrap();
            closed.store(true, Ordering::SeqCst);
        });
        // The close waits for the parked upload.
        gate.wait_parked(1);
        assert!(!closed.load(Ordering::SeqCst), "the close did not wait for the upload");
        gate.hold(false);
    });
    assert!(closed.load(Ordering::SeqCst));
    assert_eq!(threads(), 0, "no upload thread is left after close");
    // Drop with no close.
    let w = branch(&s);
    let threads = w.upload_threads();
    w.put(&noise(331, LARGE)).unwrap();
    until(&|| format!("threads: {}", threads()), || threads() == 1);
    drop(w);
    assert_eq!(threads(), 0, "no upload thread is left after drop");
}

/// Another writer takes the branch: the old writer with upload threads gets
/// `LeaseLost` at its commit, as a writer that uploads on the thread of the
/// put does, and its data is in no commit.
#[test]
fn a_lost_lease_gives_lease_lost_with_background_uploads() {
    let _dog = watchdog("a_lost_lease_gives_lease_lost_with_background_uploads", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let (s, _manual) = gated_store(&gate, &m, background_tuning(2));
    let w = branch(&s);
    let take = storage_engine::Take { force: true, ..storage_engine::Take::plain() };
    let w2 = Writer::open_branch_with(&s, "b", &mut |_, _| Ok(()), &take).unwrap();
    let large = noise(340, LARGE);
    let id = w.put(&large).unwrap();
    assert!(matches!(w.renew(), Err(Error::LeaseLost)));
    let e = w.commit(id, 0, b"");
    assert!(matches!(e, Err(Error::LeaseLost)), "{:?}", e.map(|_| ()));
    assert!(w2.head().is_none(), "the old writer made no commit");
    drop(w);
    w2.close().unwrap();
}

/// One putting thread whose own packs fill the large slots waits while
/// uploads of the store end, also when the clock moves far past the stall
/// limit, and does not give `Busy`: with the upload on its own thread it
/// would wait for that upload too (#709). The wait is on the store clock.
#[test]
fn one_putting_thread_does_not_get_busy_from_its_own_uploads() {
    let _dog = watchdog("one_putting_thread_does_not_get_busy_from_its_own_uploads", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let wait = Duration::from_millis(100);
    let (mut s, manual) = gated_store(&gate, &m, Tuning { slot_stall: wait, ..background_tuning(1) });
    let spy = Spy::new(manual.clone());
    s.clock = spy.clone();
    let w = branch(&s);
    let b = Writer::open_branch(&s, "other", &mut |_, _| Ok(())).unwrap();
    let large: Vec<Vec<u8>> = (0..2).map(|n| noise(n + 350, LARGE)).collect();
    let done = AtomicBool::new(false);
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        let p = sc.spawn(|| {
            for d in &large {
                w.put(d).unwrap();
            }
            done.store(true, Ordering::SeqCst);
        });
        let id = p.thread().id();
        gate.wait_parked(1);
        until(&|| "the second large put does not wait on the clock".to_string(), || spy.has_sliced(id));
        // An upload of the store ends before each step of 90 ms: the store
        // clock goes far past the stall limit, and the put still waits.
        for n in 0..10 {
            store_progress(&s, &b, 750 + n);
            manual.advance(wait * 9 / 10);
        }
        assert!(!done.load(Ordering::SeqCst), "the put gave up while its own upload runs");
        gate.hold(false);
    });
    assert!(done.load(Ordering::SeqCst));
    w.flush().unwrap();
    assert_eq!(large_packs(&m), 2);
}

/// Many threads that put large objects on one writer (the file writers of one
/// chunk store) share its large slots. A put that finds the slots full of the
/// background uploads of other threads waits while uploads of the store end,
/// also when the clock moves far past the stall limit, and does not give
/// `Busy`: the upload threads of the writer run these uploads, and each one
/// ends, well or with an error. The wait is on the store clock. The slot
/// bound stays: only two uploads run.
#[test]
fn a_put_does_not_get_busy_from_the_background_uploads_of_other_threads() {
    let _dog = watchdog("a_put_does_not_get_busy_from_the_background_uploads_of_other_threads", LIMIT);
    let m = Arc::new(MemShared::new());
    let gate = LargeGate::new(&m);
    let wait = Duration::from_millis(100);
    let (mut s, manual) = gated_store(&gate, &m, Tuning { slot_stall: wait, ..background_tuning(2) });
    let spy = Spy::new(manual.clone());
    s.clock = spy.clone();
    let w = branch(&s);
    let b = Writer::open_branch(&s, "other", &mut |_, _| Ok(())).unwrap();
    let large: Vec<Vec<u8>> = (0..3).map(|n| noise(n + 380, LARGE)).collect();
    gate.hold(true);
    std::thread::scope(|sc| {
        let _release = gate.releasing();
        // Two threads put one large object each. Their packs fill the two
        // slots, the uploads park in the gate, and both puts return.
        for d in &large[..2] {
            let w = &w;
            sc.spawn(move || w.put(d).unwrap()).join().unwrap();
        }
        gate.wait_parked(2);
        // A third thread finds the slots full of packs of other threads.
        let c = sc.spawn(|| w.put(&large[2]));
        let id = c.thread().id();
        until(&|| "the third large put does not wait on the clock".to_string(), || spy.has_sliced(id));
        // An upload of the store ends before each step of 90 ms: the store
        // clock goes far past the stall limit, and the put still waits.
        for n in 0..10 {
            store_progress(&s, &b, 780 + n);
            manual.advance(wait * 9 / 10);
        }
        assert_eq!(gate.parked(), 2, "only two large uploads run");
        gate.hold(false);
        let got = c.join().unwrap().expect("a wait while uploads of the store end gives no Busy");
        assert!(spy.has_sliced(id), "the put did not wait on the store clock");
        assert_eq!(w.get(&got).unwrap(), large[2]);
    });
    w.flush().unwrap();
    assert_eq!(large_packs(&m), 3, "three large packs are durable");
}

/// A store clock for the test of the snapshot of a slot wait: it passes each
/// call to a `ManualClock`, counts the slices of each thread, and, when armed
/// for a thread and a time, adds 1 to the progress count of the store inside
/// the first `now()` of that thread at or after that time, before it gives
/// the time (an upload of the store that ends between the read of the count
/// and the read of the clock of that turn). A turn of the waiter before that
/// time (it looks about once a `TICK` of real time) does not use it up.
struct BumpClock {
    clock: Arc<ManualClock>,
    progress: Arc<std::sync::atomic::AtomicU64>,
    armed: std::sync::Mutex<Option<(std::thread::ThreadId, Duration)>>,
    slices: std::sync::Mutex<std::collections::HashMap<std::thread::ThreadId, usize>>,
}

impl BumpClock {
    /// The slices of `id` so far.
    fn slices_of(&self, id: std::thread::ThreadId) -> usize {
        self.slices.lock().unwrap().get(&id).copied().unwrap_or(0)
    }
}

impl Clock for BumpClock {
    fn now(&self) -> Duration {
        let mut armed = self.armed.lock().unwrap();
        if let Some((id, at)) = *armed
            && id == std::thread::current().id()
            && self.clock.now() >= at
        {
            *armed = None;
            self.progress.fetch_add(1, Ordering::AcqRel);
        }
        drop(armed);
        self.clock.now()
    }

    fn sleep(&self, d: Duration) {
        self.clock.sleep(d);
    }

    fn slice(&self, left: Duration, s: InScope) -> Duration {
        let got = self.clock.slice(left, s);
        // Count only after the clock has the record of the wait.
        *self.slices.lock().unwrap().entry(std::thread::current().id()).or_default() += 1;
        got
    }

    fn wait_ends(&self, s: InScope) {
        self.clock.wait_ends(s);
    }

    fn track(&self, name: &str) -> Option<Box<dyn storage_engine::LoopTrack>> {
        self.clock.track(name)
    }
}

/// #853: a put that waits for a slot reads the progress count of the store
/// and the clock as one snapshot. Here an upload of the store ends between
/// its read of the count and its read of the clock, in the turn at its stall
/// deadline (the clock of the test adds to the count inside that `now()`).
/// The change came before the time that the turn reads, so the turn must see
/// it and wait on. Before, the turn paired the old count with the new time:
/// a false stall (`Busy`). In CI the same gap made a waiter see a change one
/// turn late, so its stall ended after the last step of
/// `a_writer_that_waits_for_slots_waits_while_uploads_end_and_gives_busy_at_the_stall`,
/// and that test hung until its watchdog aborted the process.
#[test]
fn a_slot_wait_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock() {
    let _dog = watchdog("a_slot_wait_sees_an_upload_end_between_its_reads_of_the_count_and_the_clock", LIMIT);
    let m = Arc::new(MemShared::new());
    let wait = Duration::from_secs(10);
    let mut s = store(&m, Tuning { pack_objects: 1, seals_in_flight: 2, slot_stall: wait, ..Tuning::default() });
    let manual = ManualClock::new();
    let clock = Arc::new(BumpClock { clock: manual.clone(), progress: s.progress.clone(), armed: Default::default(), slices: Default::default() });
    s.clock = clock.clone();
    let w = branch(&s);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n + 90, OBJECT)).collect();
    m.hold_writes(true);
    let (verdict, waiting) = std::thread::scope(|sc| {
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
        // Both slots are taken: this put waits for one.
        let c = sc.spawn(|| w.put(&data[3]));
        let id = c.thread().id();
        until(&|| "the put does not wait on the clock".to_string(), || clock.slices_of(id) > 0);
        let start = manual.now();
        // The turn of the put at its deadline reads the clock with the count
        // one more than the count that a read before the clock gives.
        *clock.armed.lock().unwrap() = Some((id, start + wait));
        manual.advance(wait);
        let fired = clock.armed.lock().unwrap().is_none();
        // The holds end: a put that still waits gets a slot and gives Ok; a
        // put that gave `Busy` at its deadline keeps that result.
        m.hold_writes(false);
        a.join().unwrap();
        b.join().unwrap();
        (c.join().unwrap(), fired)
    });
    assert!(waiting, "the upload end in the turn at the deadline did not come: the test did not run the case");
    assert!(verdict.is_ok(), "the put gave {verdict:?}: at its stall deadline it missed the upload end that came before the time it read");
    w.flush().unwrap();
}
