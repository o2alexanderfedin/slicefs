//! D-10 (#515, parts 1 and 2): a commit record holds no pack list. A plain
//! commit names a pack-list object, which is written and read page by page.
//! Consecutive commits share the pages that did not change, and the writer
//! holds no whole list.
//!
//! Each test runs on the memory backend, on a `ManualClock`, and has a
//! real-time watchdog.

use std::sync::atomic::{AtomicBool, Ordering};
use std::io::Write as _;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};
use storage::mem_shared::MemShared;
use storage::{PackKey, PackName, SharedPacks, SnapName, Space, Values};
use std::collections::BTreeSet;
use storage_engine::conformance::counting::CountingStore;
use storage_engine::conformance::{Rng, TestRefs, blob, commit_listed, condemn, list_peak, node, publish_listed};
use storage_engine::pack_list::{ListBuilder, ListReader, PackListCfg, commit_pack_vec, commit_packs};
use storage_engine::snapshot::{Origin, ROLE_LIST_INDEX, ROLE_LIST_PAGE, ROLE_SNAP, SnapshotReader};
use storage_engine::{Clock, CollectOptions, Collected, ManualClock, ObjectId, Reader, Store, Take, Writer, WriterId, collect};

const LIMIT: Duration = Duration::from_secs(300);

/// A real-time watchdog: the process aborts when the test has not dropped the
/// returned sender after `limit`, so a hang fails CI and does not block it.
fn watchdog(name: &'static str, limit: Duration) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(limit) {
            abort_watchdog(format_args!("watchdog: test {name} did not finish in {} s", limit.as_secs()));
        }
    });
    tx
}


/// #854: write fatal diagnostics directly to stderr, not libtest's captured
/// print buffer (which is discarded on abort).
fn abort_watchdog(message: std::fmt::Arguments<'_>) -> ! {
    {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{message}");
        let _ = err.flush();
    }
    std::process::abort();
}

/// One finite phase of a test, with an exact number of units of work.
type Phase = (&'static str, usize);

/// All time values are elapsed from one start, sampled under the same lock
/// as the progress counters. No unrelated thread may report progress.
struct ProgressState {
    phases: &'static [Phase],
    phase: usize,
    completed: usize,
    last: Duration,
    phase_start: Duration,
    max_gap: Duration,
    stopped: bool,
}

impl ProgressState {
    fn new(phases: &'static [Phase]) -> Self {
        assert!(!phases.is_empty() && phases.iter().all(|(_, n)| *n > 0));
        Self {
            phases,
            phase: 0,
            completed: 0,
            last: Duration::ZERO,
            phase_start: Duration::ZERO,
            max_gap: Duration::ZERO,
            stopped: false,
        }
    }

    /// Only a strictly advancing, bounded counter is progress. In particular
    /// emitting the same value repeatedly cannot keep a stalled test alive.
    fn record(&mut self, completed: usize, now: Duration) -> bool {
        let (_, expected) = self.phases[self.phase];
        assert!((self.completed..=expected).contains(&completed));
        if completed == self.completed {
            return false;
        }
        self.max_gap = self.max_gap.max(now.saturating_sub(self.last));
        self.completed = completed;
        self.last = now;
        true
    }

    /// The test can enter the next phase only after the exact count of work.
    /// Changing phases is not by itself progress.
    fn end_phase(&mut self, now: Duration) -> (&'static str, Duration, Duration) {
        let (phase, expected) = self.phases[self.phase];
        assert_eq!(self.completed, expected, "incomplete phase {phase}");
        let result = (phase, now.saturating_sub(self.phase_start), self.max_gap);
        self.phase += 1;
        self.completed = 0;
        self.phase_start = now;
        self.max_gap = Duration::ZERO;
        result
    }

    fn done(&self) -> bool {
        self.stopped
    }

    fn remaining(&self, now: Duration, limit: Duration) -> Duration {
        // #854, as #585: bound the time since the last completed unit, not
        // the total duration of a test that is still making progress.
        limit.saturating_sub(now.saturating_sub(self.last))
    }
}

/// A progress-based watchdog for the three large tests. The test itself moves
/// the counters, after completed work, not a heartbeat or a background task.
struct ProgressTrace {
    name: &'static str,
    start: Instant,
    state: Arc<(Mutex<ProgressState>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ProgressTrace {
    fn new(name: &'static str, phases: &'static [Phase]) -> Self {
        Self::with_limit(name, phases, LIMIT)
    }

    fn with_limit(name: &'static str, phases: &'static [Phase], limit: Duration) -> Self {
        let start = Instant::now();
        let state = Arc::new((Mutex::new(ProgressState::new(phases)), Condvar::new()));
        let worker = state.clone();
        let thread = std::thread::spawn(move || {
            let (lock, changed) = &*worker;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.done() {
                    return;
                }
                let now = start.elapsed();
                let remaining = state.remaining(now, limit);
                if remaining.is_zero() {
                    // The timeout decision and the phase/counter/time sample
                    // are coherent; no I/O is done under the state lock.
                    let (phase, expected) = state.phases.get(state.phase).copied().unwrap_or(("cleanup", 1));
                    let completed = state.completed;
                    let idle = now.saturating_sub(state.last);
                    drop(state);
                    abort_watchdog(format_args!(
                        "PACK_LIST_WATCHDOG test={name} phase={phase} completed={completed} expected={expected} idle_ms={} elapsed_ms={} limit_ms={}",
                        idle.as_millis(), now.as_millis(), limit.as_millis()
                    ));
                }
                // real time: watchdog: bound the wait for completed test work.
                let (next, _) = changed.wait_timeout(state, remaining).unwrap_or_else(|e| e.into_inner());
                state = next;
            }
        });
        Self { name, start, state, thread: Some(thread) }
    }

    fn step(&self, completed: usize) {
        let (lock, _) = &*self.state;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        // The watcher rechecks the latest deadline at its previous wakeup.
        // No cross-thread wake is needed for every verified page.
        state.record(completed, self.start.elapsed());
    }

    fn end_phase(&self) {
        let (lock, _) = &*self.state;
        let (phase, elapsed, gap) = {
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.end_phase(self.start.elapsed())
        };
        eprintln!("PACK_LIST_PHASE test={} phase={phase} elapsed_ms={} max_gap_ms={}", self.name, elapsed.as_millis(), gap.as_millis());
    }
}

impl Drop for ProgressTrace {
    fn drop(&mut self) {
        let (lock, changed) = &*self.state;
        {
            // A failing assertion is already a test failure; do not turn it
            // into a later watchdog abort, even if the mutex was poisoned.
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            changed.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            thread.join().expect("pack-list watchdog thread");
        }
    }
}


#[test]
fn progress_watchdog_tracks_only_completed_work() {
    const PHASES: &[Phase] = &[("input", 2), ("verify", 1)];
    let sec = Duration::from_secs;
    let mut state = ProgressState::new(PHASES);
    assert_eq!(state.remaining(sec(299), LIMIT), sec(1));
    assert_eq!(state.remaining(sec(300), LIMIT), Duration::ZERO);

    // Progress near the old absolute deadline renews the stall bound.
    assert!(state.record(1, sec(299)));
    assert_eq!(state.remaining(sec(300), LIMIT), sec(299));
    // Duplicate reports do not advance the clock, even if they are frequent.
    assert!(!state.record(1, sec(597)));
    assert_eq!(state.remaining(sec(597), LIMIT), sec(2));
    // A progressing test can outlive the absolute limit.
    assert!(state.record(2, sec(598)));
    assert_eq!(state.remaining(sec(598), LIMIT), LIMIT);
    state.end_phase(sec(598));
    assert!(!state.done());
    // Merely changing phase cannot renew a deadline.
    assert_eq!(state.remaining(sec(897), LIMIT), sec(1));
    assert!(state.record(1, sec(897)));
    state.end_phase(sec(897));
    assert_eq!(state.phase, PHASES.len());
    // The guard stays armed through teardown until its owner drops it.
    assert!(!state.done());
    state.stopped = true;
    assert!(state.done());
}

#[test]
#[should_panic(expected = "incomplete phase")]
fn progress_watchdog_cannot_skip_work() {
    let mut state = ProgressState::new(&[("verify", 2)]);
    state.record(1, Duration::ZERO);
    state.end_phase(Duration::ZERO);
}

#[test]
#[should_panic]
fn progress_watchdog_cannot_exceed_work_bound() {
    let mut state = ProgressState::new(&[("verify", 2)]);
    state.record(3, Duration::ZERO);
}

#[test]
#[should_panic]
fn progress_watchdog_cannot_move_backwards() {
    let mut state = ProgressState::new(&[("verify", 2)]);
    state.record(2, Duration::ZERO);
    state.record(1, Duration::ZERO);
}

/// Exercise the actual abort and diagnostic in a child with libtest capture
/// enabled. A short *test of the watchdog* is distinct from LIMIT, which
/// remains 300 s for the scale/merge tests. The parent has a safety guard.
#[test]
fn progress_watchdog_aborts_a_stalled_child() {
    const CHILD: &str = "SLICEFS_PACK_LIST_WATCHDOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let _trace = ProgressTrace::with_limit("intentional_stall", &[("verify", 2)], Duration::from_millis(100));
        let (tx, rx) = mpsc::channel::<()>();
        // This wait can end only if the watchdog aborts the child.
        let result = rx.recv();
        drop(tx);
        panic!("stalled child returned: {result:?}");
    }

    let _dog = watchdog("progress_watchdog_aborts_a_stalled_child", LIMIT);
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "progress_watchdog_aborts_a_stalled_child"])
        .env(CHILD, "1")
        .env_remove("RUST_TEST_NOCAPTURE")
        .output()
        .unwrap();
    assert!(!output.status.success(), "the stalled child must abort");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(output.status.signal(), Some(6), "expected SIGABRT, not a test panic");
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("PACK_LIST_WATCHDOG test=intentional_stall phase=verify completed=0 expected=2"), "{stderr}");
}

fn log_counts(phase: &str, counting: &CountingStore) {
    counting.disarm();
    eprintln!("PACK_LIST_REQUESTS phase={phase} {:?}", counting.counts());
}

/// A memory store on a manual clock, with small list pages.
fn store(cfg: PackListCfg) -> (Store, Arc<MemShared>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let clock: Arc<dyn Clock> = ManualClock::new();
    s.clock = clock;
    s.t.pack_list = cfg;
    (s, m)
}

const SMALL: PackListCfg = PackListCfg { cut_one_in: 64, max_entries: 256 };

// #854: reduce fixed per-page scratch work without increasing either memory bound.
const LARGE_TRACER: PackListCfg = PackListCfg { cut_one_in: 1024, max_entries: SMALL.max_entries };

/// `n` synthetic pack names (a counter, hashed), sorted. The packs are not
/// written.
fn names(s: &Store, n: u64, salt: u64) -> Vec<PackName> {
    let mut out = unsorted_names(s, n, salt, |_| {});
    out.sort();
    out
}

/// Keep exactly the same fixture; the large tracer observes completed batches
/// during generation, separately from sorting.
fn unsorted_names(s: &Store, n: u64, salt: u64, mut progress: impl FnMut(usize)) -> Vec<PackName> {
    let mut out = Vec::with_capacity(n as usize);
    for k in 0..n {
        out.push(PackName { key: PackKey(s.object_id(&[k.to_le_bytes(), salt.to_le_bytes()].concat()).0), len: 1000 + k });
        if (k + 1) % 1024 == 0 || k + 1 == n {
            progress((k + 1) as usize);
        }
    }
    out
}

/// Builds a list of `packs` with origins of `writer`.
fn build(s: &Store, writer: u128, packs: &[PackName]) -> (Option<SnapName>, usize) {
    let mut num = 0u64;
    let origin = Box::new(move || {
        num += 1;
        Origin { writer: WriterId(writer), num }
    });
    let mut b = ListBuilder::new(s, origin).unwrap();
    for p in packs {
        b.push(*p).unwrap();
    }
    let peak = b.peak_entries();
    (b.finish().unwrap(), peak)
}

/// The bounds of the pages of a list (first key and count of each page),
/// and the names of its objects.
fn pages(s: &Store, list: SnapName) -> (Vec<(PackKey, usize)>, Vec<SnapName>) {
    let mut r = ListReader::open(s, list).unwrap();
    let mut bounds = Vec::new();
    while let Some(p) = r.next_page().unwrap() {
        bounds.push((p[0].key, p.len()));
    }
    let mut objects = Vec::new();
    ListReader::open(s, list).unwrap().objects(list, &mut |n| objects.push(n)).unwrap();
    (bounds, objects)
}

/// The role of a stored object.
fn role(s: &Store, name: SnapName) -> u8 {
    let read = |off: u64, buf: &mut [u8]| -> storage_engine::Result<()> {
        s.packs.snap_read(name, off, buf)?;
        Ok(())
    };
    SnapshotReader::open(read, name.len, s.hasher).unwrap().role()
}

/// D-10 tracer: one commit names 500,000 packs (more than the 453,000 that
/// fit in a record of 16 MiB). The record stays small, the list reads back
/// whole and in order, and the builder and the reader hold at most a few
/// pages of entries.
#[test]
fn a_commit_names_more_than_453000_packs() {
    const N: usize = 500_000;
    let trace = ProgressTrace::new("a_commit_names_more_than_453000_packs", &[
        ("setup", 1), ("generate", N), ("sort", 1), ("writer_open", 1),
        ("build_pages", N), ("publish_close", 1), ("tag", 1),
        ("list_reader", N), ("commit_packs", N), ("object_counts", 1),
    ]);
    let m = Arc::new(MemShared::new());
    let counting = CountingStore::new(m.clone(), m);
    let mut s = Store::new(counting.clone(), counting.clone(), std::env::temp_dir());
    s.clock = ManualClock::new();
    s.t.pack_list = LARGE_TRACER;
    trace.step(1);
    trace.end_phase();

    let mut all = unsorted_names(&s, N as u64, 0, |n| trace.step(n));
    trace.end_phase();
    all.sort();
    assert_eq!(all.len(), N);
    // A historical inline entry needs at least its key and one length byte.
    assert!(all.len() * (storage::PACK_KEY + 1) > 16 * 1024 * 1024);
    trace.step(1);
    trace.end_phase();

    counting.arm();
    let w = Writer::open(&s).unwrap();
    let root = ObjectId(all[0].key.0);
    trace.step(1);
    trace.end_phase();

    // build_list calls next() only after the previous push has returned.
    // Observe completed pushes, not the next item just handed to the writer.
    let (commit, peak) = {
        let mut input = all.iter().copied();
        let mut consumed = 0;
        let mut ended = false;
        let mut tracked = std::iter::from_fn(|| {
            if ended {
                return None;
            }
            if consumed > 0 && (consumed % 1024 == 0 || consumed == N) {
                trace.step(consumed);
            }
            match input.next() {
                Some(p) => {
                    consumed += 1;
                    Some(p)
                }
                None => {
                    trace.end_phase();
                    ended = true;
                    None
                }
            }
        });
        let result = publish_listed(&w, "big", root, 0, &mut tracked).unwrap();
        assert!(ended, "the publisher must consume the iterator to its end");
        result
    };
    w.close().unwrap();
    assert!(commit.snap.is_none());
    let list = commit.list.expect("a list object");
    assert!(peak <= 2 * SMALL.max_entries, "the builder held {peak} entries");
    log_counts("publish", &counting);
    trace.step(1);
    trace.end_phase();

    // The record of the tag stays small.
    counting.arm();
    let (bytes, _) = counting.get(Space::Name, "big").unwrap().expect("the tag");
    assert!(bytes.len() < 1024, "the record has {} bytes", bytes.len());
    let read = s.tag("big").unwrap();
    assert_eq!(read, commit);
    log_counts("tag", &counting);
    trace.step(1);
    trace.end_phase();

    // Every name comes back, in order, once, one page at a time.
    counting.arm();
    let mut r = ListReader::open(&s, list).unwrap();
    assert_eq!(r.role(), ROLE_LIST_INDEX);
    let mut at = 0usize;
    let mut count = 0usize;
    while let Some(page) = r.next_page().unwrap() {
        assert!(!page.is_empty() && page.len() <= SMALL.max_entries);
        assert_eq!(page[..], all[at..at + page.len()]);
        at += page.len();
        count += 1;
        trace.step(at);
    }
    assert_eq!(at, all.len());
    assert!(count > 1000, "{count} pages");
    assert!(r.peak_entries() <= SMALL.max_entries, "the reader held {} entries", r.peak_entries());
    eprintln!(
        "tracer: record {} bytes, {count} pages, builder peak {peak} entries, reader peak {} entries",
        bytes.len(),
        r.peak_entries()
    );
    log_counts("list_reader", &counting);
    trace.end_phase();

    counting.arm();
    let mut got = 0usize;
    commit_packs(&s, &read, &mut |page| {
        assert!(!page.is_empty() && page.len() <= SMALL.max_entries);
        assert_eq!(page[..], all[got..got + page.len()]);
        got += page.len();
        trace.step(got);
        Ok(())
    })
    .unwrap();
    assert_eq!(got, all.len());
    log_counts("commit_packs", &counting);
    trace.end_phase();

    // Count stored bytes and objects without building another list in RAM.
    let (mut objects, mut stored_bytes) = (0usize, 0u64);
    s.packs.snap_each(&mut |name| {
        objects += 1;
        stored_bytes += name.len;
        Ok(())
    }).unwrap();
    assert!(objects > count, "the list pages and their index are stored");
    eprintln!("PACK_LIST_OBJECTS pages={count} objects={objects} bytes={stored_bytes}");
    trace.step(1);
    trace.end_phase();
}

/// The cut points of the pages depend only on the pack keys: two lists of
/// the same packs have pages with the same bounds. Their objects have other
/// names, since each object has its own origin.
#[test]
fn cut_points_depend_only_on_keys() {
    let _dog = watchdog("cut_points_depend_only_on_keys", LIMIT);
    let (s, _) = store(SMALL);
    let all = names(&s, 20_000, 1);
    // The second list gets each pack twice: a pack that comes again counts
    // once.
    let twice: Vec<PackName> = all.iter().flat_map(|p| [*p, *p]).collect();
    let (a, peak_a) = build(&s, 1, &all);
    let (b, peak_b) = build(&s, 2, &twice);
    let (bounds_a, objects_a) = pages(&s, a.unwrap());
    let (bounds_b, objects_b) = pages(&s, b.unwrap());
    assert_eq!(bounds_a, bounds_b);
    assert!(bounds_a.len() > 100, "{} pages", bounds_a.len());
    assert_eq!(bounds_a.iter().map(|b| b.1).sum::<usize>(), all.len());
    assert!(bounds_a.iter().all(|b| b.1 <= SMALL.max_entries));
    assert_eq!(objects_a.len(), bounds_a.len() + 1, "the index and its pages");
    assert!(objects_a.iter().all(|o| !objects_b.contains(o)), "no object name is in both lists");
    assert!(peak_a <= 2 * SMALL.max_entries && peak_b <= 2 * SMALL.max_entries);
    // A page ends at a cut key or at the page limit.
    let mut at = 0;
    for (first, n) in &bounds_a {
        assert_eq!(all[at].key, *first);
        at += n;
        assert!(SMALL.cut(&all[at - 1].key) || *n == SMALL.max_entries || at == all.len());
    }
}

/// Each list object reads back with role 1 (an index) or 2 (a page); a
/// snapshot object reads back with role 0. A short list is one page, and an
/// empty list has no object.
#[test]
fn each_object_has_its_role() {
    let _dog = watchdog("each_object_has_its_role", LIMIT);
    let (s, _) = store(SMALL);
    let (big, _) = build(&s, 3, &names(&s, 3_000, 2));
    let big = big.unwrap();
    let (_, objects) = pages(&s, big);
    assert_eq!(role(&s, objects[0]), ROLE_LIST_INDEX);
    assert!(objects[1..].iter().all(|o| role(&s, *o) == ROLE_LIST_PAGE));

    // Keys with no cut point: one page, which is the list.
    let one: Vec<PackName> = names(&s, 400, 3).into_iter().filter(|p| !SMALL.cut(&p.key)).take(100).collect();
    let (short, _) = build(&s, 4, &one);
    let short = short.unwrap();
    assert_eq!(role(&s, short), ROLE_LIST_PAGE);
    let (bounds, objects) = pages(&s, short);
    assert_eq!(bounds, vec![(one[0].key, 100)]);
    assert_eq!(objects, vec![short]);
    assert_eq!(build(&s, 5, &[]).0, None);

    let w = Writer::open(&s).unwrap();
    let data = w.put(&blob(1)).unwrap();
    let root = w.put_node(&node(&[data]), &[(data, 0)]).unwrap();
    let c = w.publish_with_snapshot("snap", root, 1, b"", &TestRefs).unwrap();
    w.close().unwrap();
    assert_eq!(role(&s, c.snap.unwrap()), ROLE_SNAP);
}

const STEP: Duration = Duration::from_secs(1);
/// The most virtual time of one collector round.
const ROUND: Duration = Duration::from_secs(3600);

/// A memory store on a manual clock that the caller drives, with small list
/// pages. An object of 64 bytes or more has a pack of its own.
fn driven() -> (Store, Arc<MemShared>, Arc<ManualClock>) {
    let m = Arc::new(MemShared::new());
    let mut s = Store::new(m.clone(), m.clone(), std::env::temp_dir());
    let clock = ManualClock::new();
    let c: Arc<dyn Clock> = clock.clone();
    s.clock = c;
    s.t.pack_list = SMALL;
    s.t.small_object_max = 32;
    s.t.large_object_min = 64;
    (s, m, clock)
}

/// One collector round, with the clock moved while it waits.
fn round(s: &Store, clock: &ManualClock) -> Collected {
    let o = CollectOptions { grace: Duration::from_secs(30), ..CollectOptions::default() };
    clock.drive(STEP, ROUND, || collect(s, &TestRefs, &o).unwrap())
}

/// True when the object is in the store.
fn there(s: &Store, name: SnapName) -> bool {
    let mut b = [0u8; 1];
    s.packs.snap_read(name, 0, &mut b).is_ok()
}

/// The names of the objects of a list.
fn objects(s: &Store, list: SnapName) -> Vec<SnapName> {
    pages(s, list).1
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

/// A node over `n` new objects of `w`, from `seed`.
fn tree(w: &Writer, seed: u64, n: u64) -> (ObjectId, Vec<ObjectId>) {
    let ids: Vec<ObjectId> = (0..n).map(|k| w.put(&noise(seed * 1000 + k, 200)).unwrap()).collect();
    let refs: Vec<(ObjectId, u8)> = ids.iter().map(|i| (*i, 0)).collect();
    (w.put_node(&node(&ids), &refs).unwrap(), ids)
}

/// D-8, D-10: a branch commit, a plain tag, a tag of a held commit and a
/// new branch from a held commit each name a list object (a branch or a tag
/// from a held commit names the one of its source, with no copy); a commit
/// with a snapshot object names only that object. A reader of each reads
/// every object.
#[test]
fn every_commit_names_a_list_or_its_snapshot() {
    let _dog = watchdog("every_commit_names_a_list_or_its_snapshot", LIMIT);
    let (s, _, _) = driven();
    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let (root, ids) = tree(&b, 1, 20);
    let c1 = b.commit(root, 1, b"").unwrap();
    assert!(c1.snap.is_none());
    let list = c1.list.expect("a branch commit names a list");
    let packs = storage_engine::pack_list::commit_pack_vec(&s, &c1).unwrap();
    assert!(packs.len() > 20, "{} packs", packs.len());
    // No pack changed since the commit: the tag names the list of the head
    // (D-10, shared pages).
    let tag = b.publish("t", root, 1, b"").unwrap();
    assert!(tag.snap.is_none());
    assert_eq!(tag.list, Some(list));

    // From a held commit: the list of the source.
    let held = Reader::open_branch(&s, "b", true).unwrap();
    let w = Writer::open(&s).unwrap();
    let adopted = w.publish_from("adopted", &held, root, 1, b"").unwrap();
    assert_eq!((adopted.list, adopted.snap), (Some(list), None));
    let nb = Writer::open_branch_from(&s, "nb", &held, root, 1, b"", &mut |_, _| Ok(()), &Take::plain()).unwrap();
    assert_eq!(nb.head().unwrap().list, Some(list));
    nb.close().unwrap();
    held.close().unwrap();

    // A snapshot commit names only its snapshot object; a tag of it as a
    // held commit names that object as its list.
    let snap = b.commit_with_snapshot(root, 1, b"", &TestRefs).unwrap();
    assert!(snap.snap.is_some() && snap.list.is_none());
    let seed = b.publish_with_snapshot("s", root, 1, b"", &TestRefs).unwrap();
    assert!(seed.snap.is_some() && seed.list.is_none());
    let held = Reader::open_tag(&s, "s", true).unwrap();
    let from_snap = w.publish_from("from-snap", &held, root, 1, b"").unwrap();
    assert_eq!((from_snap.list, from_snap.snap), (seed.snap, None));
    held.close().unwrap();
    w.close().unwrap();
    b.close().unwrap();

    for name in ["t", "adopted", "s", "from-snap"] {
        let r = Reader::open_tag(&s, name, false).unwrap();
        for id in ids.iter().chain([&root]) {
            r.get(id).unwrap();
        }
    }
    for name in ["b", "nb"] {
        let r = Reader::open_branch(&s, name, false).unwrap();
        for id in ids.iter().chain([&root]) {
            r.get(id).unwrap();
        }
    }
}

/// D-10, T-49-11: a tag whose record has no inline pack and whose list
/// names 300 real packs, and a branch with three commits. Collector rounds
/// delete no list object that a live commit or a hold names, and no pack of
/// such a list: the collector reads the list, not the record.
#[test]
fn a_round_keeps_the_lists_of_live_commits() {
    let _dog = watchdog("a_round_keeps_the_lists_of_live_commits", LIMIT);
    let (s, m, clock) = driven();
    let w = Writer::open(&s).unwrap();
    let (root, ids) = tree(&w, 1, 300);
    w.flush().unwrap();
    let mut packs = Vec::new();
    m.each(&mut |l| {
        packs.push(l.name);
        Ok(())
    })
    .unwrap();
    packs.sort();
    assert!(packs.len() >= 300, "{} packs", packs.len());
    let (tag, _) = publish_listed(&w, "t", root, 1, &mut packs.iter().copied()).unwrap();
    w.close().unwrap();
    let tag_objects = objects(&s, tag.list.unwrap());
    assert!(tag_objects.len() > 2, "an index and its pages");

    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut heads = Vec::new();
    for k in 0..3 {
        let (r, _) = tree(&b, 10 + k, 5);
        heads.push(b.commit(r, 1, b"").unwrap());
    }
    b.close().unwrap();
    let held = Reader::open_tag(&s, "t", true).unwrap();

    for _ in 0..3 {
        round(&s, &clock);
    }
    for o in &tag_objects {
        assert!(there(&s, *o), "the list object {o} of the tag is there");
    }
    let head = heads.last().unwrap();
    for o in objects(&s, head.list.unwrap()) {
        assert!(there(&s, o), "the list object {o} of the branch head is there");
    }
    let mut now = Vec::new();
    m.each(&mut |l| {
        now.push(l.name);
        Ok(())
    })
    .unwrap();
    for p in &packs {
        assert!(now.contains(p), "the pack {p} of the list is there");
    }
    held.close().unwrap();
    let r = Reader::open_tag(&s, "t", false).unwrap();
    for id in ids.iter().chain([&root]) {
        r.get(id).unwrap();
    }
}

/// D-10: the list objects that no commit names go through condemn, doom
/// and delete; a list object that a live writer writes now (its origin is
/// at the floor of the writer or above) stays.
#[test]
fn a_round_frees_a_list_that_no_commit_names() {
    let _dog = watchdog("a_round_frees_a_list_that_no_commit_names", LIMIT);
    let (s, _, clock) = driven();
    let b = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let mut heads = Vec::new();
    for k in 0..3 {
        let (r, _) = tree(&b, 10 + k, 300);
        heads.push(b.commit(r, 1, b"").unwrap());
    }
    b.close().unwrap();
    let live = objects(&s, heads[2].list.unwrap());
    // A page that the head shares with an older list stays (D-10). A page
    // that heads 0 and 1 share and head 2 does not is one object: it is
    // deleted once, so it counts once (#578). Thus a set, not a list.
    let old: BTreeSet<SnapName> =
        heads[..2].iter().flat_map(|h| objects(&s, h.list.unwrap())).filter(|o| !live.contains(o)).collect();
    assert!(old.len() > 4 && live.len() > 2, "{} old objects, {} live", old.len(), live.len());

    // A list that a live writer has in flight, and one of no writer.
    let w = Writer::open(&s).unwrap();
    let all = names(&s, 1000, 9);
    let id = w.id();
    let mut b = ListBuilder::new(&s, Box::new(move || Origin { writer: id, num: 1 << 40 })).unwrap();
    for p in all.iter().filter(|p| !SMALL.cut(&p.key)).take(50) {
        b.push(*p).unwrap();
    }
    let flight = b.finish().unwrap().unwrap();
    let (orphan, _) = build(&s, 999, &all);
    let orphan = objects(&s, orphan.unwrap());

    // The writer renews on the clock while each round runs. The renew thread
    // is a tracked loop (#600, as #581): after its sleep ends, the clock does
    // not move until the thread sleeps again or ends. With no track, a late
    // thread could see the clock pass the whole limit before it sees the
    // stop flag, or pass the lease time before it renews. The track starts
    // before the clock moves.
    let mut snaps = 0;
    for _ in 0..2 {
        let stop = AtomicBool::new(false);
        let ended = AtomicBool::new(false);
        let (ready, started) = mpsc::channel();
        snaps += std::thread::scope(|sc| {
            sc.spawn(|| {
                let _track = s.clock.track("renewer");
                ready.send(()).unwrap();
                while !stop.load(Ordering::SeqCst) {
                    s.clock.sleep(Duration::from_secs(5));
                    w.renew().unwrap();
                }
                // Before the track ends: when the clock is settled, `ended` is set.
                ended.store(true, Ordering::SeqCst);
            });
            started.recv().unwrap();
            let done = round(&s, &clock);
            stop.store(true, Ordering::SeqCst);
            clock.advance_until(STEP, ROUND, || ended.load(Ordering::SeqCst));
            done.snaps
        });
    }
    for o in old.iter().chain(&orphan) {
        assert!(!there(&s, *o), "the object {o} that no commit names is gone");
    }
    // Each object that no commit names is deleted once: count the distinct
    // ones. The orphan list has packs of its own, so no object of it is in
    // `old`.
    let gone: BTreeSet<SnapName> = old.iter().chain(&orphan).copied().collect();
    assert!(snaps >= gone.len() as u64, "{snaps} objects deleted, {} expected", gone.len());
    for o in &live {
        assert!(there(&s, *o), "the list object {o} of the head is there");
    }
    assert!(there(&s, flight), "the list in flight is there");
    w.close().unwrap();
    let r = Reader::open_branch(&s, "b", false).unwrap();
    r.get(&heads[2].root).unwrap();
}

/// The names of the list objects (pages and indexes) in the store.
fn list_objects(s: &Store) -> BTreeSet<SnapName> {
    let mut out = BTreeSet::new();
    s.packs
        .snap_each(&mut |n| {
            out.insert(n);
            Ok(())
        })
        .unwrap();
    out.retain(|n| role(s, *n) != ROLE_SNAP);
    out
}

/// The list objects that `list` names and `before` does not have, and
/// those that it names and `before` has.
fn new_and_shared(s: &Store, list: SnapName, before: &BTreeSet<SnapName>) -> (Vec<SnapName>, Vec<SnapName>) {
    objects(s, list).into_iter().partition(|o| !before.contains(o))
}

/// The pages of `new` whose packs are not a page of `old`. A merge from
/// `old` writes these and the index, and names each other page again (D-10).
/// How many there are depends on where the change falls: a new cut key splits
/// a page, and next to a page that ends at `max_entries` the end moves.
fn fresh_pages(s: &Store, old: SnapName, new: SnapName) -> usize {
    let read = |list| {
        let mut r = ListReader::open(s, list).unwrap();
        let mut out = Vec::new();
        while let Some(p) = r.next_page().unwrap() {
            out.push(p);
        }
        out
    };
    let old: BTreeSet<Vec<PackName>> = read(old).into_iter().collect();
    read(new).iter().filter(|p| !old.contains(*p)).count()
}

/// D-10 tracer: a branch commit whose list has 20,000 packs, then a commit
/// with one new pack. The second commit writes only the pages whose packs
/// changed and the index; each other page of its list is a page of the first
/// list. The second list is the first one and the new pack. (The count of
/// changed pages depends on the random key of the new pack: see
/// `a_page_that_ends_at_max_entries_moves_its_end`.)
#[test]
fn a_commit_with_one_new_pack_writes_only_its_changed_pages() {
    let _dog = watchdog("a_commit_with_one_new_pack_writes_only_its_changed_pages", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 20_000, 7);
    let c1 = commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let l1 = c1.list.expect("a list");
    let p1 = commit_pack_vec(&s, &c1).unwrap();
    assert_eq!(p1.len(), 20_001);
    let before = list_objects(&s);

    let root = w.put(&noise(2, 200)).unwrap();
    let c2 = w.commit(root, 1, b"").unwrap();
    let l2 = c2.list.expect("a list");
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, l1, l2) + 1, "the commit wrote a page that did not change");
    let (new, shared) = new_and_shared(&s, l2, &before);
    assert_eq!(new.len(), written);
    let first = objects(&s, l1);
    for o in &shared {
        assert!(first.contains(o), "the page {o} is not of the first list");
    }
    assert!(shared.len() > 250, "{} shared pages", shared.len());

    let p2 = commit_pack_vec(&s, &c2).unwrap();
    let added: Vec<&PackName> = p2.iter().filter(|p| p1.binary_search(p).is_err()).collect();
    assert_eq!(added.len(), 1, "one new pack");
    assert_eq!(p2.len(), p1.len() + 1, "no pack is lost");
    eprintln!("one new pack: {written} list objects written, {} pages shared", shared.len());
    w.close().unwrap();
}

/// D-10: a commit that drops a pack (the collector named it, and it is gone)
/// writes only the pages whose packs changed and the index.
#[test]
fn a_removed_pack_changes_one_page() {
    let _dog = watchdog("a_removed_pack_changes_one_page", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 20_000, 8);
    let c1 = commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let p1 = commit_pack_vec(&s, &c1).unwrap();
    let gone = big[10_000];
    condemn(&s, &[gone]).unwrap();
    w.refresh().unwrap();
    let before = list_objects(&s);

    let c2 = w.commit(root, 1, b"").unwrap();
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, c1.list.unwrap(), c2.list.unwrap()) + 1);
    let p2 = commit_pack_vec(&s, &c2).unwrap();
    let want: Vec<PackName> = p1.iter().filter(|p| **p != gone).copied().collect();
    assert_eq!(p2, want);
    eprintln!("one removed pack: {written} list objects written");
    w.close().unwrap();
}

/// T-49-22: a merge gives the same set of packs as a new build, with no pack
/// lost or repeated, and the same pages (the cut rule depends only on the
/// keys). A merge with no change, or with added packs that the base has,
/// writes nothing and gives the base.
#[test]
fn a_merge_gives_the_pages_of_a_new_build() {
    let _dog = watchdog("a_merge_gives_the_pages_of_a_new_build", LIMIT);
    let (s, _) = store(SMALL);
    let all = names(&s, 6_000, 9);
    let mut rng = Rng::new(3);
    let mut cur: Vec<PackName> = all.iter().filter(|_| rng.below(10) < 6).copied().collect();
    let (mut list, _) = build(&s, 1, &cur);
    for round in 0..30u64 {
        let (added, removed): (Vec<PackName>, Vec<PackName>) = match round % 5 {
            // No change, and packs that the base has.
            0 => (Vec::new(), Vec::new()),
            1 => (cur.iter().filter(|_| rng.below(100) == 0).copied().collect(), Vec::new()),
            _ => {
                let n = 1 + rng.below(if round % 5 == 4 { 400 } else { 6 });
                let mut add = BTreeSet::new();
                let mut rem = BTreeSet::new();
                for _ in 0..n {
                    let p = all[rng.below(all.len() as u64) as usize];
                    match cur.binary_search(&p).is_ok() {
                        true => rem.insert(p),
                        false => add.insert(p),
                    };
                }
                (add.into_iter().collect(), rem.into_iter().collect())
            }
        };
        let writer = WriterId(100 + round as u128);
        let mut num = 0u64;
        let origin = Box::new(move || {
            num += 1;
            Origin { writer, num }
        });
        let m = ListBuilder::merge(&s, origin, list, &added, &removed).unwrap();
        let mut want: BTreeSet<PackName> = cur.iter().copied().collect();
        want.extend(&added);
        for p in &removed {
            want.remove(p);
        }
        cur = want.into_iter().collect();
        let got = match m.list {
            Some(l) => {
                let mut got = Vec::new();
                let mut r = ListReader::open(&s, l).unwrap();
                while let Some(page) = r.next_page().unwrap() {
                    got.extend(page);
                }
                got
            }
            None => Vec::new(),
        };
        assert_eq!(got, cur, "round {round}");
        let (fresh, _) = build(&s, 9_000 + round as u128, &cur);
        assert_eq!(pages(&s, m.list.unwrap()).0, pages(&s, fresh.unwrap()).0, "round {round}: the pages of a new build");
        if round % 5 < 2 {
            assert_eq!((m.list, m.written), (list, 0), "round {round}: no change");
        }
        assert!(m.peak <= 2 * SMALL.max_entries + 64, "round {round}: peak {}", m.peak);
        list = m.list;
    }
}

/// D-10: the writer holds no whole list. A branch whose head list has 50,000
/// packs makes ten commits with a few new packs each; the most list entries
/// that a commit held (pages of the merge, the open page, the index buffer,
/// and the added and removed packs) does not grow with the list.
#[test]
fn the_writer_holds_no_whole_list() {
    let _dog = watchdog("the_writer_holds_no_whole_list", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let root = w.put(&noise(1, 200)).unwrap();
    let big = names(&s, 50_000, 11);
    commit_listed(&w, root, 1, &mut big.iter().copied()).unwrap();
    let mut last = None;
    for k in 0..10u64 {
        for j in 0..3u64 {
            w.put(&noise(100 + k * 10 + j, 200)).unwrap();
        }
        let root = w.put(&noise(100 + k * 10 + 9, 200)).unwrap();
        last = Some(w.commit(root, 1, b"").unwrap());
    }
    let peak = list_peak(&w);
    assert!(peak < 2 * SMALL.max_entries + 64, "the writer held {peak} list entries");
    let packs = commit_pack_vec(&s, &last.unwrap()).unwrap();
    assert_eq!(packs.len(), 50_000 + 1 + 40);
    eprintln!("ten commits on a list of 50,000 packs: list peak {peak} entries");
    w.close().unwrap();
    // A new writer of the branch does not read the list at its open.
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    assert_eq!(list_peak(&w), 0);
    w.close().unwrap();
}

/// D-10, D-8: the first commit after a snapshot commit writes its list in one
/// pass from the dictionary of the snapshot object (all pages new); the
/// next commit shares pages with it.
#[test]
fn the_first_commit_after_a_snapshot_head() {
    let _dog = watchdog("the_first_commit_after_a_snapshot_head", LIMIT);
    let (s, _, _) = driven();
    let w = Writer::open_branch(&s, "b", &mut |_, _| Ok(())).unwrap();
    let (root, _) = tree(&w, 1, 5_000);
    let c1 = w.commit_with_snapshot(root, 1, b"", &TestRefs).unwrap();
    assert!(c1.snap.is_some() && c1.list.is_none());
    let dict = commit_pack_vec(&s, &c1).unwrap();
    assert!(dict.len() > 5_000, "{} packs", dict.len());

    let before = list_objects(&s);
    let r2 = w.put(&noise(9_000_001, 200)).unwrap();
    let c2 = w.commit(r2, 1, b"").unwrap();
    let l2 = c2.list.expect("a list");
    let (new, shared) = new_and_shared(&s, l2, &before);
    assert!(shared.is_empty(), "a page of a snapshot object has no name");
    assert!(new.len() > 20, "{} objects", new.len());
    let p2 = commit_pack_vec(&s, &c2).unwrap();
    assert_eq!(p2.len(), dict.len() + 1);

    let before = list_objects(&s);
    let r3 = w.put(&noise(9_000_002, 200)).unwrap();
    let c3 = w.commit(r3, 1, b"").unwrap();
    let l3 = c3.list.unwrap();
    let written = list_objects(&s).difference(&before).count();
    assert_eq!(written, fresh_pages(&s, l2, l3) + 1);
    let (_, shared) = new_and_shared(&s, l3, &before);
    let second = objects(&s, l2);
    // The objects of the second list that the third does not name: its index
    // and its pages whose packs changed.
    assert!(shared.iter().all(|o| second.contains(o)));
    assert_eq!(second.len() - shared.len(), fresh_pages(&s, l3, l2) + 1);
    eprintln!("after a snapshot head: {} objects in one pass, then {written} written", new.len());
    w.close().unwrap();
}

/// A key at place `at` of the key order (with the tag of the store hash); a
/// cut key when `cut`.
fn key_at(s: &Store, at: u64, cut: bool) -> PackName {
    let mut key = [0u8; storage::PACK_KEY];
    key[0] = s.object_id(b"").0[0];
    key[1..9].copy_from_slice(&at.to_be_bytes());
    key[storage::PACK_KEY - 4..].copy_from_slice(&u32::from(!cut).to_le_bytes());
    PackName { key: PackKey(key), len: at }
}

/// D-10: the end of a page at `max_entries` is not set by a key, so one new
/// pack in or just before such a page moves that end, and the merge writes
/// pages up to the next page start that the two lists have in common. A page
/// that keeps its packs is named again (also when a new pack comes after its
/// last pack, #836). Each merge gives the packs and the pages of a new build;
/// the counts of written objects are exact. (`c` = a cut key.)
#[test]
fn a_page_that_ends_at_max_entries_moves_its_end() {
    let _dog = watchdog("a_page_that_ends_at_max_entries_moves_its_end", LIMIT);
    let (s, _) = store(PackListCfg { cut_one_in: 64, max_entries: 4 });
    let at = |k: u64, cut: bool| key_at(&s, k, cut);
    let keys = |ks: &[(u64, bool)]| ks.iter().map(|&(k, c)| at(k, c)).collect::<Vec<PackName>>();
    let mut writer = 1u128;
    // The merge of `base` with `added` and `removed`: it gives the packs and
    // the page bounds of a new build of the result. Gives the merge and the
    // base list.
    let mut merge = |base: &[PackName], added: &[PackName], removed: &[PackName]| {
        writer += 2;
        let (list, _) = build(&s, writer, base);
        let w = WriterId(writer + 1);
        let mut num = 0u64;
        let origin = Box::new(move || {
            num += 1;
            Origin { writer: w, num }
        });
        let m = ListBuilder::merge(&s, origin, list, added, removed).unwrap();
        let want: BTreeSet<PackName> = base.iter().chain(added).filter(|p| !removed.contains(p)).copied().collect();
        let want: Vec<PackName> = want.into_iter().collect();
        let mut got = Vec::new();
        let mut r = ListReader::open(&s, m.list.unwrap()).unwrap();
        while let Some(page) = r.next_page().unwrap() {
            got.extend(page);
        }
        assert_eq!(got, want, "the packs of the merge");
        let (fresh, _) = build(&s, writer + 100_000, &want);
        assert_eq!(pages(&s, m.list.unwrap()).0, pages(&s, fresh.unwrap()).0, "the pages of a new build");
        (m, list.unwrap())
    };
    let page = |l: SnapName, i: usize| objects(&s, l)[1 + i];
    let counts = |l: SnapName| pages(&s, l).0.iter().map(|b| b.1).collect::<Vec<usize>>();

    // Pages: [10 20c] [30 40 50 60] (ends at max_entries) [70 75 80c] [90c].
    let base = keys(&[(10, false), (20, true), (30, false), (40, false), (50, false), (60, false), (70, false), (75, false), (80, true), (90, true)]);
    // Pages that end at cut keys: a plain key changes one page; a cut key
    // splits one page; and the index.
    assert_eq!(merge(&base, &[at(72, false)], &[]).0.written, 2);
    assert_eq!(merge(&base, &[at(15, true)], &[]).0.written, 3);
    // A plain key after the cut key 20, in the key range [10, 30) of the first
    // page: that page is named again, the end of [30 .. 60] moves by one, and
    // [60 70 75 80c] is new.
    let (m, l) = merge(&base, &[at(25, false)], &[]);
    assert_eq!(m.written, 3);
    assert_eq!(page(m.list.unwrap(), 0), page(l, 0), "the first page is named again");
    // A cut key after the cut key 20: one new page [25c], and both pages
    // next to it are named again.
    let (m, l) = merge(&base, &[at(25, true)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!((page(m.list.unwrap(), 0), page(m.list.unwrap(), 2)), (page(l, 0), page(l, 1)));
    // A plain key after the page that ends at max_entries: that page is named
    // again, [65 70 75 80c] is new.
    let (m, l) = merge(&base, &[at(65, false)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!(page(m.list.unwrap(), 1), page(l, 1), "the page at max_entries is named again");
    // A cut key in the page that ends at max_entries: [30 40 45c], then
    // [50 60 70 75] ends at max_entries, then [80c]; the index.
    let (m, _) = merge(&base, &[at(45, true)], &[]);
    assert_eq!(m.written, 4);
    assert_eq!(counts(m.list.unwrap()), vec![2, 3, 4, 1, 1]);
    // A removed pack in a page and a new pack after its last pack: that page
    // and the next one change.
    assert_eq!(merge(&base, &[at(85, false)], &[at(75, false)]).0.written, 3);
    // An open last page [90] (no cut key, under max_entries): a key after it
    // goes into that page, which is written again.
    let open = keys(&[(10, false), (20, true), (30, false), (40, false), (50, false), (60, false), (70, false), (75, false), (80, true), (90, false)]);
    let (m, _) = merge(&open, &[at(95, false)], &[]);
    assert_eq!(m.written, 2);
    assert_eq!(counts(m.list.unwrap()), vec![2, 4, 3, 2]);
}

// ---------------------------------------------------------------------------
// #836: the merge checked against a model of the cut rule, with seeded keys.
// ---------------------------------------------------------------------------

/// The pages of a new build of `packs` (rising order of the key) by the cut
/// rule alone: a page ends after a cut key or at `max_entries` packs, and the
/// last page ends with the list. A model that uses no code of the builder.
fn model_pages(cfg: PackListCfg, packs: &[PackName]) -> Vec<Vec<PackName>> {
    let mut out = Vec::new();
    let mut page = Vec::new();
    for p in packs {
        page.push(*p);
        if cfg.cut(&p.key) || page.len() >= cfg.max_entries {
            out.push(std::mem::take(&mut page));
        }
    }
    if !page.is_empty() {
        out.push(page);
    }
    out
}

/// The packs of each page of `list`, in order (no page for `None`).
fn read_pages(s: &Store, list: Option<SnapName>) -> Vec<Vec<PackName>> {
    let Some(list) = list else {
        return Vec::new();
    };
    let mut r = ListReader::open(s, list).unwrap();
    let mut out = Vec::new();
    while let Some(p) = r.next_page().unwrap() {
        out.push(p);
    }
    out
}

/// The page objects of `list`, in the order of its pages: a list of one page
/// is that page; a longer list is its index and then its pages.
fn page_objects(s: &Store, list: Option<SnapName>) -> Vec<SnapName> {
    let Some(list) = list else {
        return Vec::new();
    };
    let all = objects(s, list);
    match all.len() {
        1 => all,
        _ => all[1..].to_vec(),
    }
}

/// The count of all objects of the snapshot space of the store.
fn snap_count(s: &Store) -> usize {
    let mut n = 0;
    s.packs
        .snap_each(&mut |_| {
            n += 1;
            Ok(())
        })
        .unwrap();
    n
}

/// One merge of `base` with `added` and `removed` (each in rising order of
/// the key), with the origins of `writer`, and every check of #836 on it:
/// - the new list holds exactly `base + added - removed`, in order, each
///   pack once (no loss, no duplicate);
/// - its pages are those of a new build by the cut rule ([`model_pages`]);
/// - each page object that the base names too stands for the same packs
///   (it reads alone as that page), and `reused` counts these;
/// - `written` is the count of objects of the new list that the base does
///   not name, and the store got exactly that many new objects;
/// - no written page has the packs of a page of the base (no page is written
///   again with no change), also when packs of `added` are in the base
///   already (the writer sends such packs: see
///   `a_pack_that_comes_again_with_a_new_pack_after_it`);
/// - with no change the result is `base`, and nothing is written;
/// - the merge holds at most two pages and the index buffer.
fn check_merge(s: &Store, base: Option<SnapName>, added: &[PackName], removed: &[PackName], writer: u128) -> storage_engine::pack_list::Merged {
    let cfg = s.t.pack_list;
    let old_pages = read_pages(s, base);
    let old: Vec<PackName> = old_pages.iter().flatten().copied().collect();
    let old_objects: BTreeSet<SnapName> = base.map(|b| objects(s, b)).unwrap_or_default().into_iter().collect();
    let old_page_set: BTreeSet<&Vec<PackName>> = old_pages.iter().collect();
    let before = snap_count(s);

    let mut num = 0u64;
    let origin = Box::new(move || {
        num += 1;
        Origin { writer: WriterId(writer), num }
    });
    let m = ListBuilder::merge(s, origin, base, added, removed).unwrap();

    let mut want: BTreeSet<PackName> = old.iter().copied().collect();
    want.extend(added);
    for p in removed {
        want.remove(p);
    }
    let want: Vec<PackName> = want.into_iter().collect();
    let new_pages = read_pages(s, m.list);
    let got: Vec<PackName> = new_pages.iter().flatten().copied().collect();
    assert_eq!(got.len(), want.len(), "the count of packs of the merge");
    assert_eq!(got, want, "the packs of the merge");
    assert!(got.windows(2).all(|w| w[0].key < w[1].key), "the packs are in rising order, each once");
    assert_eq!(new_pages, model_pages(cfg, &want), "the pages of a new build");
    assert_eq!(m.list.is_none(), want.is_empty(), "an empty list has no object");

    let new_objects = m.list.map(|l| objects(s, l)).unwrap_or_default();
    let fresh: Vec<SnapName> = new_objects.iter().filter(|o| !old_objects.contains(o)).copied().collect();
    assert_eq!(m.written as usize, fresh.len(), "written: the objects of the new list that the base does not name");
    assert_eq!(snap_count(s) - before, fresh.len(), "the merge stored only the objects of its list");
    let names = page_objects(s, m.list);
    assert_eq!(names.len(), new_pages.len());
    let mut reused = 0u64;
    for (name, page) in names.iter().zip(&new_pages) {
        if old_objects.contains(name) {
            reused += 1;
            assert!(there(s, *name), "the page {name} that the list names again is there");
            assert_eq!(read_pages(s, Some(*name)), vec![page.clone()], "the page {name} that the list names again has its packs");
            assert!(old_page_set.contains(page), "a page named again is a page of the base");
        } else {
            assert!(!old_page_set.contains(page), "a page with no change is written again: {} packs", page.len());
        }
    }
    assert_eq!(m.reused, reused, "reused: the pages of the base that the new list names");
    if m.list == base {
        assert_eq!(m.written, 0, "no change writes nothing");
        assert_eq!(got, old);
    }
    if got == old {
        assert_eq!((m.list, m.written), (base, 0), "with no change the result is the base");
    }
    assert!(m.peak <= 2 * cfg.max_entries + 64, "peak {}", m.peak);
    m
}

/// A free place of the key order in the open range (`lo`, `hi`), next to
/// `lo` when `near_lo`, else next to `hi`; `None` when the range is full.
fn free_place(used: &BTreeSet<u64>, lo: u64, hi: u64, near_lo: bool) -> Option<u64> {
    let mut at = if near_lo { lo.checked_add(1)? } else { hi.checked_sub(1)? };
    loop {
        if at <= lo || at >= hi {
            return None;
        }
        if !used.contains(&at) {
            return Some(at);
        }
        at = if near_lo { at + 1 } else { at - 1 };
    }
}

/// The change of one merge of the seeded test: packs added and removed,
/// aimed at the pages of `cur` (a list with the pages `pages`). Places are
/// the order of the keys ([`key_at`]).
fn seeded_change(s: &Store, rng: &mut Rng, cfg: PackListCfg, cur: &[PackName], pages: &[Vec<PackName>]) -> (Vec<PackName>, Vec<PackName>) {
    let place = |p: &PackName| p.len;
    let mut used: BTreeSet<u64> = cur.iter().map(place).collect();
    let mut added: BTreeSet<PackName> = BTreeSet::new();
    let mut removed: BTreeSet<PackName> = BTreeSet::new();
    let cut = |rng: &mut Rng| rng.below(u64::from(cfg.cut_one_in)) == 0;
    let add = |used: &mut BTreeSet<u64>, added: &mut BTreeSet<PackName>, at: Option<u64>, c: bool| {
        if let Some(at) = at {
            used.insert(at);
            added.insert(key_at(s, at, c));
        }
    };
    // The open range after page `i`: from its last pack to the next page.
    let gap = |i: usize| {
        let lo = place(pages[i].last().unwrap());
        let hi = pages.get(i + 1).map_or(u64::MAX, |p| place(&p[0]));
        (lo, hi)
    };
    let ops = 1 + rng.below(4);
    for _ in 0..ops {
        let n = pages.len() as u64;
        let op = rng.below(12);
        if n == 0 {
            // No list: a new pack, which also goes in one case of three.
            let p = key_at(s, 1 + rng.below(1 << 40), cut(rng));
            if !used.contains(&p.len) {
                used.insert(p.len);
                added.insert(p);
                if rng.below(3) == 0 {
                    removed.insert(p);
                }
            }
            continue;
        }
        let i = rng.below(n) as usize;
        match op {
            // Just after the last pack of a page (a closed page, or the last).
            0 => {
                let (lo, hi) = gap(i);
                let c = cut(rng);
                let at = free_place(&used, lo, hi, true);
                add(&mut used, &mut added, at, c);
            }
            // Just before the first pack of the next page.
            1 => {
                let (lo, hi) = gap(i);
                let c = cut(rng);
                let at = free_place(&used, lo, hi, false);
                add(&mut used, &mut added, at, c);
            }
            // Inside a page.
            2 if pages[i].len() >= 2 => {
                let j = rng.below(pages[i].len() as u64 - 1) as usize;
                let c = cut(rng);
                let at = free_place(&used, place(&pages[i][j]), place(&pages[i][j + 1]), rng.below(2) == 0);
                add(&mut used, &mut added, at, c);
            }
            // `max_entries` plain packs in the gap after a page: they fill
            // whole pages, so the next page starts where it started.
            3 => {
                let (lo, hi) = gap(i);
                let mut at = lo;
                for _ in 0..cfg.max_entries {
                    let Some(next) = free_place(&used, at, hi, true) else { break };
                    add(&mut used, &mut added, Some(next), false);
                    at = next;
                }
            }
            // Before the first pack, or after the last pack.
            4 => {
                let c = cut(rng);
                let at = match rng.below(2) {
                    0 => free_place(&used, 0, place(&cur[0]), rng.below(2) == 0),
                    _ => free_place(&used, place(cur.last().unwrap()), u64::MAX, true),
                };
                add(&mut used, &mut added, at, c);
            }
            // A pack of the list goes.
            5 => {
                removed.insert(cur[rng.below(cur.len() as u64) as usize]);
            }
            // The last pack of a page goes (the pack that ends the page).
            6 => {
                removed.insert(*pages[i].last().unwrap());
            }
            // The last pack of a page comes again, with a new pack after it.
            7 => {
                added.insert(*pages[i].last().unwrap());
                let (lo, hi) = gap(i);
                let c = cut(rng);
                let at = free_place(&used, lo, hi, true);
                add(&mut used, &mut added, at, c);
            }
            // A pack that the list does not have goes; a new pack comes and
            // goes in the same merge.
            8 => {
                // In the gap after page `i`, or before the first pack.
                let (lo, hi) = if rng.below(3) == 0 { (0, place(&cur[0])) } else { gap(i) };
                if let Some(at) = free_place(&used, lo, hi, rng.below(2) == 0) {
                    used.insert(at);
                    let p = key_at(s, at, cut(rng));
                    removed.insert(p);
                    if rng.below(2) == 0 {
                        added.insert(p);
                    }
                }
            }
            // A pack of the list comes and goes in the same merge.
            9 => {
                let p = cur[rng.below(cur.len() as u64) as usize];
                added.insert(p);
                removed.insert(p);
            }
            // A page goes whole.
            10 => {
                removed.extend(pages[i].iter().copied());
            }
            // A new pack at a random place.
            _ => {
                let c = cut(rng);
                let at = 1 + rng.below(1 << 40);
                if !used.contains(&at) {
                    add(&mut used, &mut added, Some(at), c);
                }
            }
        }
    }
    (added.into_iter().collect(), removed.into_iter().collect())
}

/// #836, T-49-22: thousands of seeded merges on small pages (`max_entries`
/// 4 to 16, `cut_one_in` 2 to 16): many pages end at `max_entries`. Each seed
/// builds a list of up to 80 packs (or starts with no list) and makes a
/// chain of merges, each on the list of the last one. The changes aim at the
/// pages: packs just after the last pack of a page, just before the next
/// page, inside a page, a run of `max_entries` packs in one gap, before the
/// first and after the last pack, removed packs (also the last pack of a
/// page and a whole page), a pack that comes and goes in one merge (also
/// before the first pack and with no list), a pack that comes again. Each merge passes [`check_merge`].
#[test]
fn seeded_merges_keep_every_pack_and_the_pages_of_a_new_build() {
    const SEEDS: u64 = 1_200;
    const STEPS: u64 = 6;
    let trace = ProgressTrace::new("seeded_merges_keep_every_pack_and_the_pages_of_a_new_build", &[
        ("verified_merges", (SEEDS * STEPS) as usize),
    ]);
    let mut merges = 0u64;
    let (mut reused, mut written, mut new_arm) = (0u64, 0u64, 0u64);
    for seed in 0..SEEDS {
        let mut rng = Rng::new(seed);
        let cfg = PackListCfg { cut_one_in: 1 << (1 + rng.below(4)), max_entries: 4 + rng.below(13) as usize };
        let (s, _) = store(cfg);
        let n = match rng.below(8) {
            0 => 0,
            _ => rng.below(81),
        };
        let mut cur: Vec<PackName> = (1..=n).map(|k| key_at(&s, k << 24, rng.below(u64::from(cfg.cut_one_in)) == 0)).collect();
        let (mut list, _) = build(&s, 1, &cur);
        assert_eq!(read_pages(&s, list), model_pages(cfg, &cur), "seed {seed}: the model is the cut rule of the builder");
        for step in 0..STEPS {
            let pages = model_pages(cfg, &cur);
            let (added, removed) = seeded_change(&s, &mut rng, cfg, &cur, &pages);
            let m = check_merge(&s, list, &added, &removed, 1_000 + u128::from(step));
            // A page named again that a change of its key range came after:
            // the new arm of the merge (#836).
            let gap_add = pages.iter().enumerate().any(|(i, p)| {
                let last = p.last().unwrap().key;
                let end = pages.get(i + 1).map(|q| q[0].key);
                added.iter().any(|a| a.key > last && end.is_none_or(|e| a.key < e))
            });
            if gap_add && m.reused > 0 {
                new_arm += 1;
            }
            merges += 1;
            reused += m.reused;
            written += m.written;
            list = m.list;
            cur = read_pages(&s, list).into_iter().flatten().collect();
            trace.step(merges as usize);
        }
    }
    eprintln!("seeded merges: {SEEDS} seeds, {merges} merges, {reused} pages named again, {written} objects written, {new_arm} merges with a gap add and a page named again");
    assert!(new_arm > 2_000, "the seeds reach the case of #836: {new_arm}");
    trace.end_phase();
}

/// The base of the edge cases (`max_entries` 4; `c` = a cut key):
/// [10 20c] [30 40 50 60] (ends at max_entries) [70 75 80c] [90c].
fn edge_base(s: &Store) -> Vec<PackName> {
    let ks = [(10, false), (20, true), (30, false), (40, false), (50, false), (60, false), (70, false), (75, false), (80, true), (90, true)];
    ks.iter().map(|&(k, c)| key_at(s, k, c)).collect()
}

/// The count of packs of each page of `list`.
fn counts_of(s: &Store, list: Option<SnapName>) -> Vec<usize> {
    read_pages(s, list).iter().map(Vec::len).collect()
}

/// #836: edge cases of the merge, each through [`check_merge`] (packs, pages
/// of a new build, pages named again, exact written count), with the exact
/// counts here too: no list, a list of one page, a pack at the very start
/// and the very end, a pack after the last pack of the last page, the last
/// pack of a page that ends at `max_entries` removed, a pack added and one
/// removed in one merge, a page named again before a page that becomes too
/// big, a run of `max_entries` packs after a page that ends at max_entries,
/// a pack that comes and goes (before the first page, in a gap, with no
/// list), and all packs removed.
#[test]
fn merge_edge_cases_around_pages_that_end_at_max_entries() {
    let _dog = watchdog("merge_edge_cases_around_pages_that_end_at_max_entries", LIMIT);
    let (s, _) = store(PackListCfg { cut_one_in: 64, max_entries: 4 });
    let at = |k: u64, c: bool| key_at(&s, k, c);
    let mut writer = 10u128;
    let mut next = || {
        writer += 1;
        writer
    };
    let base = edge_base(&s);
    let fresh = |packs: &[PackName], w: u128| build(&s, w, packs).0;

    // No list: a merge with no pack gives no list; packs give a new build.
    let m = check_merge(&s, None, &[], &[], next());
    assert_eq!((m.list, m.written, m.reused), (None, 0, 0));
    let m = check_merge(&s, None, &[at(10, false), at(20, true), at(30, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 0, vec![2, 1]));

    // A list of one open page [10 20 30]: it is the list, with no index.
    let one = fresh(&[at(10, false), at(20, false), at(30, false)], next());
    let m = check_merge(&s, one, &[at(5, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (1, 0, vec![4]));
    let m = check_merge(&s, one, &[at(40, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (1, 0, vec![4]));
    let m = check_merge(&s, one, &[at(40, false), at(50, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 0, vec![4, 1]));
    // A list of one closed page [10 20c]: a pack after it starts a new page,
    // and the page is named again.
    let closed = fresh(&[at(10, false), at(20, true)], next());
    let m = check_merge(&s, closed, &[at(30, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (2, 1, vec![2, 1]));
    assert_eq!(page_objects(&s, m.list)[0], closed.unwrap());

    let list = fresh(&base, next());
    // At the very start: the first page and the index.
    let m = check_merge(&s, list, &[at(5, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (2, 3, vec![3, 4, 3, 1]));
    // After the last pack of the last page (it ends at the cut key 90): the
    // last page is named again, the new pack starts a new page.
    let m = check_merge(&s, list, &[at(95, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (2, 4, vec![2, 4, 3, 1, 1]));
    // The last pack of the page that ends at max_entries goes: its end moves
    // to 70, and [75 80c] is new.
    let m = check_merge(&s, list, &[], &[at(60, false)], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 2, vec![2, 4, 2, 1]));
    // A pack comes in the gap after page 0 and the first pack of page 0
    // goes: page 0 changes, so it is not named again.
    let m = check_merge(&s, list, &[at(25, false)], &[at(10, false)], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (4, 1, vec![1, 4, 4, 1]));
    // Two packs in the gap after page 0, before the page that ends at
    // max_entries: page 0 is named again, the next page gets too big and
    // splits, up to [80c]; [90c] is named again.
    let m = check_merge(&s, list, &[at(25, false), at(27, false)], &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (4, 2, vec![2, 4, 4, 1, 1]));
    let names = page_objects(&s, m.list);
    let old = page_objects(&s, list);
    assert_eq!((names[0], names[4]), (old[0], old[3]));
    // A pack in the gap and the remove of a pack that the list does not
    // have: as the pack alone.
    let m = check_merge(&s, list, &[at(25, false)], &[at(26, false)], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 2, vec![2, 4, 4, 1]));
    // `max_entries` packs after the page that ends at max_entries: that page
    // is named again, the new packs fill one page, and the next pages are
    // named again.
    let run: Vec<PackName> = (61..=64).map(|k| at(k, false)).collect();
    let m = check_merge(&s, list, &run, &[], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (2, 4, vec![2, 4, 4, 3, 1]));
    // A new pack that comes and goes: no change, the result is the base.
    let m = check_merge(&s, list, &[at(25, false)], &[at(25, false)], next());
    assert_eq!((m.list, m.written, m.reused), (list, 0, 4));
    // A pack of the list that comes and goes: it is removed.
    let m = check_merge(&s, list, &[at(40, false)], &[at(40, false)], next());
    assert_eq!(counts_of(&s, m.list), vec![2, 4, 2, 1]);
    // A new pack before the first pack that comes and goes: no change.
    let m = check_merge(&s, list, &[at(5, false)], &[at(5, false)], next());
    assert_eq!((m.list, m.written, m.reused), (list, 0, 4));
    // Two new packs after page 0, one of which comes and goes: page 0 is
    // named again, and only the other new pack starts the next page.
    let m = check_merge(&s, list, &[at(25, false), at(27, false)], &[at(25, false)], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 2, vec![2, 4, 4, 1]));
    // No list, and a new pack that comes and goes: only the other pack.
    let m = check_merge(&s, None, &[at(10, false), at(20, true)], &[at(10, false)], next());
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (1, 0, vec![1]));
    // All packs go: no list, nothing written.
    let m = check_merge(&s, list, &[], &base, next());
    assert_eq!((m.list, m.written), (None, 0));
    // All packs but page 0 go: the list is page 0 alone, named again, and
    // nothing is written.
    let m = check_merge(&s, list, &[], &base[2..], next());
    assert_eq!((m.list, m.written, m.reused), (Some(page_objects(&s, list)[0]), 0, 1));
}

/// #836: the last pack of a closed page comes again with a new pack after
/// it. A commit of the writer sends such packs: a pin of an old object (a
/// `put_node` that names it) adds the pack of that object to the added
/// packs, and that pack is in the list already. A pack that the page has
/// already is no change, so the page is named again and the new pack starts
/// the next page: the same objects as for the new pack alone.
#[test]
fn a_pack_that_comes_again_with_a_new_pack_after_it() {
    let _dog = watchdog("a_pack_that_comes_again_with_a_new_pack_after_it", LIMIT);
    let (s, _) = store(PackListCfg { cut_one_in: 64, max_entries: 4 });
    let base = edge_base(&s);
    let (list, _) = build(&s, 1, &base);
    for again in [key_at(&s, 20, true), key_at(&s, 10, false)] {
        let m = check_merge(&s, list, &[again, key_at(&s, 25, false)], &[], 2 + u128::from(again.len));
        assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (3, 2, vec![2, 4, 4, 1]));
        assert_eq!(page_objects(&s, m.list)[0], page_objects(&s, list)[0], "page 0 is named again");
    }
    // A pack that comes again and a removed pack in the same page: the page
    // changes.
    let m = check_merge(&s, list, &[key_at(&s, 20, true), key_at(&s, 25, false)], &[key_at(&s, 10, false)], 99);
    assert_eq!((m.written, m.reused, counts_of(&s, m.list)), (4, 1, vec![1, 4, 4, 1]));
}

/// The inputs of the probe of #836 (`.planning/debug/836-pack-list-four-objects.md`):
/// the 20,000 packs of `names(.., 20_000, 7)` with the SMALL pages, built
/// with the origins of writer 1, and for seed `i` the root pack and the new
/// pack of the two commits of the D-10 tracer.
fn probe_inputs(s: &Store, i: u64) -> (PackName, PackName) {
    let r1 = PackName { key: PackKey(s.object_id(&[b"r1".as_slice(), &i.to_le_bytes()].concat()).0), len: 7 };
    let n = PackName { key: PackKey(s.object_id(&[b"nn".as_slice(), &i.to_le_bytes()].concat()).0), len: 8 };
    (r1, n)
}

/// #836 regression: the 17 seeds of the probe that wrote 4 list objects for
/// one new pack before the fix, with the exact counts now. In the 12 gap
/// seeds the new pack comes after the cut key that ends page P, and the next
/// page ends at max_entries: P is named again (before the fix it was written
/// again with the same packs), the next page moves its end, and one more
/// page and the index are written (3). In the 5 split seeds the new pack is
/// a cut key inside a page that ends at max_entries: the page splits, the
/// rest and the next page pass max_entries, so three pages and the index are
/// written (4, also before the fix: those pages all change).
#[test]
fn the_seeds_of_836_write_their_exact_counts() {
    let _dog = watchdog("the_seeds_of_836_write_their_exact_counts", LIMIT);
    let (s, _, _) = driven();
    let (base, _) = build(&s, 1, &names(&s, 20_000, 7));
    let gap = [2825u64, 3732, 4439, 5870, 5926, 6059, 6977, 8595, 13716, 16725, 17362, 18835];
    let split = [2048u64, 3256, 3483, 4900, 10009];
    for (seeds, want) in [(&gap[..], 3u64), (&split[..], 4)] {
        for &i in seeds {
            let (r1, n) = probe_inputs(&s, i);
            let id = 1000 + 2 * u128::from(i);
            let m1 = check_merge(&s, base, &[r1], &[], id);
            let m2 = check_merge(&s, m1.list, &[n], &[], id + 1);
            let l1 = m1.list.unwrap();
            let pages = read_pages(&s, Some(l1));
            // The page whose key range holds the new pack, and the page that
            // holds the keys around it.
            let range = pages.iter().rposition(|p| p[0].key <= n.key).unwrap_or(0);
            let inside = n.key <= pages[range].last().unwrap().key;
            let forced = |p: &Vec<PackName>| !SMALL.cut(&p.last().unwrap().key);
            eprintln!("seed {i}: written {}, page {range} inside {inside}, n cut {}", m2.written, SMALL.cut(&n.key));
            assert_eq!(m2.written, want, "seed {i}: the list objects of the commit of the new pack");
            match want {
                3 => {
                    assert!(!inside && !forced(&pages[range]) && forced(&pages[range + 1]), "seed {i}: a gap before a page at max_entries");
                    assert!(page_objects(&s, m2.list).contains(&page_objects(&s, Some(l1))[range]), "seed {i}: the page before the new pack is named again");
                }
                _ => assert!(inside && SMALL.cut(&n.key) && forced(&pages[range]), "seed {i}: a cut key inside a page at max_entries"),
            }
        }
    }
}

/// #836, the shape of the CI case: the 20,000 packs of SMALL pages, a root
/// pack and one new pack, over 300 seeds (after the 17 above). Each merge
/// passes [`check_merge`]: the list is the packs and the pages of a new
/// build, and it writes only the pages whose packs changed and the index.
#[test]
fn one_new_pack_on_20000_packs_writes_only_changed_pages() {
    let trace = ProgressTrace::new("one_new_pack_on_20000_packs_writes_only_changed_pages", &[
        ("setup", 1), ("verified_seeds", 300),
    ]);
    let (s, _, _) = driven();
    let (base, _) = build(&s, 1, &names(&s, 20_000, 7));
    trace.step(1);
    trace.end_phase();
    let mut hist = std::collections::BTreeMap::<u64, u64>::new();
    for i in 20_000..20_300u64 {
        let (r1, n) = probe_inputs(&s, i);
        let id = 1000 + 2 * u128::from(i);
        let m1 = check_merge(&s, base, &[r1], &[], id);
        let m2 = check_merge(&s, m1.list, &[n], &[], id + 1);
        assert!((2..=4).contains(&m2.written), "seed {i}: {} objects", m2.written);
        *hist.entry(m2.written).or_default() += 1;
        trace.step((i - 20_000 + 1) as usize);
    }
    eprintln!("one new pack on 20,000 packs: objects written {hist:?}");
    trace.end_phase();
}
