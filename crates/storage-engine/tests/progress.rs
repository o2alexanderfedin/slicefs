//! The store-wide progress count (STALL-01): +1 at each end of a pack upload,
//! on each path (ok, error, upload thread), kept by the `Store` when a
//! writer is replaced.

use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use storage::PackName;
use storage::SharedPacks;
use storage::mem_shared::MemShared;
use storage_engine::{Store, Tuning, Writer};

const OBJECT: usize = 1500;
/// A large object: the raw size is at `large_object_min` or more.
const LARGE: usize = 1500;
/// An ordinary object: between `small_object_max` and `large_object_min`.
const MIDDLE: usize = 500;

/// The real time after which the watchdog of a test aborts the process.
const LIMIT: Duration = Duration::from_secs(60);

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

/// The classes of the tests below: a put of `LARGE` bytes is one large pack
/// of its own; a put of `MIDDLE` bytes goes to an ordinary pack of one entry.
/// The upload threads of large packs are on.
fn background_tuning(large_slots: usize) -> Tuning {
    Tuning {
        small_object_max: 100,
        large_object_min: 1000,
        pack_objects: 1,
        seals_in_flight: 2,
        large_seals_in_flight: Some(large_slots),
        background_uploads: true,
        ..Tuning::default()
    }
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

/// An ok end, an error end, and the upload of the failed pack again: each is
/// one end. The error is of kind `Io`, which is not tried again: one try.
#[test]
fn an_ok_end_and_an_error_end_each_count_once() {
    let _dog = watchdog("an_ok_end_and_an_error_end_each_count_once", LIMIT);
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning::default());
    let w = branch(&s);
    let before = w.progress();
    w.put(&noise(1, OBJECT)).unwrap();
    w.flush().unwrap();
    assert_eq!(w.progress(), before + 1, "an ok end");
    m.fail_next_writes(1);
    w.put(&noise(2, OBJECT)).unwrap();
    w.flush().unwrap_err();
    assert_eq!(w.progress(), before + 2, "an error end");
    w.flush().unwrap();
    assert_eq!(w.progress(), before + 3, "the upload of the failed pack again");
    assert_eq!(s.progress.load(Ordering::Acquire), w.progress());
}

/// Four large packs (an upload thread each) and four ordinary packs: the count
/// goes up by the number of pack names that were written. No failure is
/// injected, so each upload end wrote exactly one name.
#[test]
fn each_pack_upload_counts_once_also_on_an_upload_thread() {
    let _dog = watchdog("each_pack_upload_counts_once_also_on_an_upload_thread", LIMIT);
    let m = Arc::new(MemShared::new());
    let s = store(&m, background_tuning(2));
    let w = branch(&s);
    let before = w.progress();
    let packs = packs_of(&m).len();
    for n in 0..4 {
        w.put(&noise(100 + n, LARGE)).unwrap();
    }
    for n in 0..4 {
        w.put(&noise(200 + n, MIDDLE)).unwrap();
    }
    w.flush().unwrap();
    let made = packs_of(&m).len() - packs;
    assert_eq!((w.progress() - before) as usize, made);
    assert!(made >= 5, "packs written: {made}");
}

/// The count is on the `Store`: a new writer of the same `Store` keeps it.
#[test]
fn the_count_is_on_the_store_and_a_new_writer_does_not_reset_it() {
    let _dog = watchdog("the_count_is_on_the_store_and_a_new_writer_does_not_reset_it", LIMIT);
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning::default());
    let w1 = Writer::open(&s).unwrap();
    w1.put(&noise(300, OBJECT)).unwrap();
    w1.flush().unwrap();
    w1.close().unwrap();
    let c = s.progress.load(Ordering::Acquire);
    assert!(c >= 1, "the first writer counted: {c}");
    let w2 = Writer::open(&s.clone()).unwrap();
    assert_eq!(w2.progress(), c, "a new writer does not reset the count");
    w2.put(&noise(301, OBJECT)).unwrap();
    w2.flush().unwrap();
    assert_eq!(w2.progress(), c + 1);
}

/// WR-02 of the Phase 68 review: an upload that ends ok on a thread that
/// already unwinds counts once. The guard of the upload must not count the
/// end again just because the thread is panicking.
#[test]
fn an_upload_end_inside_an_unwind_counts_once() {
    /// Flushes the writer when it drops, so the upload runs during the unwind.
    struct FlushOnDrop<'a>(&'a Writer);
    impl Drop for FlushOnDrop<'_> {
        fn drop(&mut self) {
            assert!(std::thread::panicking(), "the flush runs during an unwind");
            self.0.flush().unwrap();
        }
    }

    let _dog = watchdog("an_upload_end_inside_an_unwind_counts_once", LIMIT);
    let m = Arc::new(MemShared::new());
    let s = store(&m, Tuning::default());
    let w = branch(&s);
    let before = w.progress();
    let packs = packs_of(&m).len();
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _flush = FlushOnDrop(&w);
        w.put(&noise(400, OBJECT)).unwrap();
        panic!("an unrelated panic of the caller");
    }));
    assert!(run.is_err());
    assert_eq!(packs_of(&m).len() - packs, 1, "the flush wrote one pack");
    assert_eq!(w.progress(), before + 1, "one upload end, one step");
}
