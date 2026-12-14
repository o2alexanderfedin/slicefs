//! Product tests of the fault ledger (`scripts/fault-ledger.tsv`, INT-03) on
//! the front. Each test sets a fault switch of `MemShared`, runs the front
//! under it, and asserts that the switch fired (`fired(..) > 0`), so a switch
//! that does nothing fails its own test. The switches themselves are tested in
//! `crates/storage/tests/mem_shared.rs`.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use chunk_store::{Blake3_256, ChunkStore, Error, ObjectHasher, ObjectId, Options};
use storage::mem_shared::{MemShared, Switch};

/// Bytes that do not compress, different for each `n`.
fn noise(n: u64, len: usize) -> Vec<u8> {
    let mut x = n.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// A front on `mem`, with small packs (so a few puts seal a pack) and
/// `objects` objects at most in a pack.
fn small_front(mem: &Arc<MemShared>, objects: usize) -> ChunkStore {
    ChunkStore::on_mem_tuned(mem.clone(), Options::default(), |t| {
        t.pack_bytes = 64 << 10;
        t.max_object = 16 << 10;
        t.pack_objects = objects;
    })
    .unwrap()
}

/// Waits until `held()` calls are parked in the backend, at most 5 s.
fn wait_held(held: impl Fn() -> usize, n: usize) {
    let end = Instant::now() + Duration::from_secs(5);
    while held() != n {
        assert!(Instant::now() < end, "parked calls: {}", held());
        // real time: event poll: the parked-call count of the test backend
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The real time after which the watchdog of a test aborts the process.
const LIMIT: Duration = Duration::from_secs(60);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`. A call that waits for a parked backend call
/// never returns (the test lets the parked call go only after it), so the
/// watchdog turns that hang into a failure.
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

/// A full disk fails the put that seals a pack, with an error of kind
/// `StorageFull`. The front is not failed: the objects that were taken stay,
/// and after the space comes back the store works and syncs.
#[test]
fn a_full_disk_fails_the_put_and_the_store_works_again_after() {
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 2);
    let first = s.put(&noise(0, 8000)).unwrap();
    s.sync().unwrap();
    mem.set_space_left(Some(0));
    let mut taken: Vec<(ObjectId, Vec<u8>)> = vec![(first, noise(0, 8000))];
    let mut err = None;
    for i in 1..16 {
        let data = noise(i, 8000);
        match s.put(&data) {
            Ok(id) => taken.push((id, data)),
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    let err = err.expect("a pack write failed");
    assert!(matches!(&err, Error::Io(e) if e.kind() == std::io::ErrorKind::StorageFull), "{err:?}");
    assert!(mem.fired(Switch::SpaceLeft) > 0, "the full disk was the cause");
    assert!(!s.is_failed(), "a full disk does not fail the front");
    mem.set_space_left(None);
    let id = s.put(&noise(99, 8000)).unwrap();
    taken.push((id, noise(99, 8000)));
    s.sync().unwrap();
    for (id, data) in &taken {
        assert_eq!(&s.read(id).unwrap(), data);
    }
}

/// A read that fails gives an error, never other bytes: `read` is an `Io`
/// error and `get` is `None`. `fail_reads_after(n)` lets reads pass, then
/// fails each one until it is cleared.
#[test]
fn a_read_error_gives_no_data_not_wrong_data() {
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 4);
    let data: Vec<Vec<u8>> = (0..8).map(|i| noise(i, 6000)).collect();
    let ids: Vec<ObjectId> = data.iter().map(|d| s.put(d).unwrap()).collect();
    s.sync().unwrap();

    mem.fail_reads(true);
    for id in &ids {
        assert!(matches!(s.read(id), Err(Error::Io(_))), "a read error is an Io error");
        assert!(s.get(id).is_none());
    }
    assert!(mem.fired(Switch::FailReads) > 0, "the failed reads were the cause");
    mem.fail_reads(false);
    for (id, d) in ids.iter().zip(&data) {
        assert_eq!(&s.read(id).unwrap(), d);
    }

    // The first read passes; from then on every read fails, until it is cleared.
    mem.fail_reads_after(1);
    let mut ok = 0;
    let mut failed = 0;
    for (id, d) in ids.iter().zip(&data) {
        match s.read(id) {
            Ok(got) => {
                assert_eq!(&got, d, "bytes that pass are the right ones");
                assert_eq!(failed, 0, "no read passes after the first failure");
                ok += 1;
            }
            Err(Error::Io(_)) => failed += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(ok >= 1 && failed >= 1, "{ok} reads passed, {failed} failed");
    assert!(mem.fired(Switch::FailReadsAfter) > 0, "the failed reads were the cause");
    mem.clear_fail_reads_after();
    for (id, d) in ids.iter().zip(&data) {
        assert_eq!(&s.read(id).unwrap(), d);
    }
}

/// A pack write that fails fails the sync. The objects stay in the front, a
/// later sync writes the pack again, and only a sync that returned Ok made the
/// objects durable: after a crash they are there; after a crash with no good
/// sync they are not (and never as other bytes).
#[test]
fn a_failed_pack_write_fails_the_sync_and_a_later_sync_succeeds_only_when_durable() {
    let data: Vec<Vec<u8>> = (0..3).map(|i| noise(i, 5000)).collect();

    // A failed write, then a good sync: durable.
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 64);
    let ids: Vec<ObjectId> = data.iter().map(|d| s.put(d).unwrap()).collect();
    mem.fail_next_writes(1);
    assert!(s.sync().is_err(), "the sync fails with the pack write");
    assert!(mem.fired(Switch::FailWrites) > 0, "the failed write was the cause");
    s.sync().unwrap();
    mem.crash();
    drop(s);
    let s = small_front(&mem, 64);
    for (id, d) in ids.iter().zip(&data) {
        assert_eq!(&s.read(id).unwrap(), d, "durable after the good sync");
    }

    // Writes that keep failing: the sync keeps failing, and a crash loses the objects.
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 64);
    let ids: Vec<ObjectId> = data.iter().map(|d| s.put(d).unwrap()).collect();
    mem.fail_writes(true);
    assert!(s.sync().is_err());
    assert!(s.sync().is_err(), "a later sync fails too while the writes fail");
    mem.crash();
    mem.fail_writes(false);
    drop(s);
    let s = small_front(&mem, 64);
    for id in &ids {
        assert!(s.read(id).is_err(), "not durable: the object is not there");
        assert!(s.get(id).is_none());
    }

    // A write that fails after one that passed: the seals of two packs, the
    // second fails; a later sync writes it again.
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 2);
    mem.fail_write_after(1);
    let mut put = Vec::new();
    let mut failed = 0;
    for i in 0..8 {
        let d = noise(100 + i, 5000);
        match s.put(&d) {
            Ok(id) => put.push((id, d)),
            Err(_) => failed += 1,
        }
    }
    assert_eq!(failed, 1, "one seal failed after one passed");
    assert!(mem.fired(Switch::FailWrites) > 0, "the failed write was the cause");
    s.sync().unwrap();
    for (id, d) in &put {
        assert_eq!(&s.read(id).unwrap(), d);
    }
}

/// A full pack whose upload is parked in the backend does not stop puts and
/// reads of other threads: they return while the upload is still parked.
#[test]
fn put_and_read_pass_a_held_seal() {
    let _dog = watchdog("put_and_read_pass_a_held_seal", LIMIT);
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 2);
    let data: Vec<Vec<u8>> = (0..4).map(|n| noise(n, 3000)).collect();
    mem.hold_writes(true);
    let mut ids = Vec::new();
    std::thread::scope(|sc| {
        // The third put fills the pack, and its upload waits in the backend.
        let a = sc.spawn(|| data[..3].iter().map(|d| s.put(d).unwrap()).collect::<Vec<_>>());
        wait_held(|| mem.held_writes(), 1);
        let id4 = s.put(&data[3]).unwrap();
        assert_eq!(s.read(&id4).unwrap(), data[3], "from the open pack");
        let first = Blake3_256.id(&data[0]);
        assert_eq!(s.read(&first).unwrap(), data[0], "from the pack that waits");
        assert_eq!(mem.held_writes(), 1, "the calls returned while the upload is parked");
        mem.hold_writes(false);
        ids.extend(a.join().unwrap());
        ids.push(id4);
    });
    assert!(mem.fired(Switch::HoldWrites) > 0, "a pack write was parked");
    s.sync().unwrap();
    for (id, d) in ids.iter().zip(&data) {
        assert_eq!(&s.read(id).unwrap(), d);
    }
}

/// A lease renewal that is parked in a swap does not stop puts and reads:
/// they return while the swap is still parked.
#[test]
fn reads_pass_a_held_swap() {
    let _dog = watchdog("reads_pass_a_held_swap", LIMIT);
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 64);
    let kept = s.put(&noise(1, 4000)).unwrap();
    s.sync().unwrap();
    mem.hold_swaps(true);
    std::thread::scope(|sc| {
        let renew = sc.spawn(|| s.renew());
        wait_held(|| mem.held_swaps(), 1);
        let id = s.put(&noise(2, 4000)).unwrap();
        assert_eq!(s.read(&id).unwrap(), noise(2, 4000));
        assert_eq!(s.read(&kept).unwrap(), noise(1, 4000), "a read of a pack");
        assert_eq!(mem.held_swaps(), 1, "the calls returned while the swap is parked");
        mem.hold_swaps(false);
        renew.join().unwrap().unwrap();
    });
    assert!(mem.fired(Switch::HoldSwaps) > 0, "a swap was parked");
}

/// A read of a pack that is parked in the backend does not stop puts: they
/// return while the read is still parked.
#[test]
fn a_cold_read_does_not_block_puts() {
    let _dog = watchdog("a_cold_read_does_not_block_puts", LIMIT);
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 64);
    let cold = s.put(&noise(1, 4000)).unwrap();
    s.sync().unwrap();
    mem.hold_reads(true);
    std::thread::scope(|sc| {
        let read = sc.spawn(|| s.read(&cold));
        wait_held(|| mem.held_reads(), 1);
        for i in 10..20 {
            let id = s.put(&noise(i, 4000)).unwrap();
            assert_eq!(s.read(&id).unwrap(), noise(i, 4000), "a read of the open pack");
        }
        assert_eq!(mem.held_reads(), 1, "the puts returned while the cold read is parked");
        mem.hold_reads(false);
        assert_eq!(read.join().unwrap().unwrap(), noise(1, 4000));
    });
    assert!(mem.fired(Switch::HoldReads) > 0, "a pack read was parked");
}

/// A crash keeps every object that a sync made durable, and what it loses is
/// gone, not changed: a new front reads the right bytes or nothing.
#[test]
fn a_crash_keeps_every_synced_object_and_no_wrong_data() {
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 8);
    let synced: Vec<(ObjectId, Vec<u8>)> = (0..6).map(|i| (s.put(&noise(i, 5000)).unwrap(), noise(i, 5000))).collect();
    s.sync().unwrap();
    let later: Vec<(ObjectId, Vec<u8>)> = (10..14).map(|i| (s.put(&noise(i, 5000)).unwrap(), noise(i, 5000))).collect();
    mem.crash();
    assert!(mem.fired(Switch::Crash) > 0);
    drop(s);
    let s = small_front(&mem, 8);
    for (id, d) in &synced {
        assert_eq!(&s.read(id).unwrap(), d, "a synced object survives the crash");
    }
    for (id, d) in &later {
        match s.read(id) {
            Ok(got) => assert_eq!(&got, d, "an object that survived has its bytes"),
            Err(_) => assert!(s.get(id).is_none()),
        }
    }
}

/// A byte of an object that changed gives `Corrupt` for that object, never
/// other bytes; the other objects read.
#[test]
fn a_damaged_object_is_corrupt_never_wrong_data() {
    let mem = Arc::new(MemShared::new());
    let s = small_front(&mem, 64);
    let bad = s.put(&noise(1, 6000)).unwrap();
    s.sync().unwrap();
    // The first bytes of a pack are its first object.
    let mut packs = Vec::new();
    {
        use storage::SharedPacks;
        mem.each(&mut |l| {
            packs.push(l.name);
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(packs.len(), 1);
    mem.damage(packs[0], 0);
    assert!(mem.fired(Switch::Damage) > 0);
    let good = s.put(&noise(2, 6000)).unwrap();
    s.sync().unwrap();
    assert!(matches!(s.read(&bad), Err(Error::Corrupt(_))), "{:?}", s.read(&bad).map(|b| b.len()));
    assert!(s.get(&bad).is_none());
    assert_eq!(s.read(&good).unwrap(), noise(2, 6000));
}
