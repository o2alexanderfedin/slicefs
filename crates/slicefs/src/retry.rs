//! The retry of a request that meets a busy store, off the request thread
//! (Phase 44, CORR-04, issue #174).
//!
//! A write, flush or fsync whose attempt ends on a busy store (a slow pack
//! seal or sync, issue #170) used to pause and try again on its own thread, for
//! up to 60 s. With `--workers 1` (the default on macOS) there is no pool: the
//! request runs on the FUSE reader thread, so the mount answered nothing in
//! that time. Now the first attempt runs on the request thread as before. If it
//! meets a busy store, the request is parked here: its reply moves into a
//! [`Parked`] item, the request thread returns, and the thread
//! `slicefs-retry-0` tries again after a pause (50 ms, doubled up to 1 s), with
//! no lock held between two attempts.
//!
//! Rules:
//! - Order. One inode has one FIFO queue. Only the head item of a queue runs;
//!   it stays in the queue during its attempt, so a request to that inode sees
//!   the queue and waits behind it ([`RetryPark::park_behind`]). An item that
//!   waits behind another one makes its first attempt on the retry thread, after
//!   the item in front of it is done.
//! - Memory. The payload bytes of the parked items are at most
//!   [`pool::QUEUE_BYTES`], as in the request queue of the pool; each item
//!   also holds one `Patience` (a few words, not per byte). A request over the
//!   bound waits for space while the store makes progress. The wait ends after
//!   `stall_limit` with no store progress or at the request deadline (then the
//!   request fails with EIO), or at once at a stop. An item with no payload
//!   (flush, fsync, release) is always admitted.
//! - Time. An item holds the [`Patience`] of its request, started on the
//!   request thread before the first attempt: the stall limit
//!   (`mount.stall_limit`), the sliding deadline of the request and the stop
//!   flag of the store. Each attempt runs in a `RequestScope` with that
//!   deadline. The item is checked before each attempt and after each busy
//!   one: it ends with EIO after `stall_limit` with no store progress, or at
//!   the deadline. A stop makes the item due at once; it gets one last
//!   attempt and then ends.
//! - Release (D-06, REL-01). A release on a busy store replies `Ok` at
//!   once and parks the rest of its work: a [`Parked::endless`] item with
//!   weight 0 and no deadline. The stall limit does not end it. At each
//!   stall period with no store progress it counts `busy_limit` once,
//!   prints one line with its inode, and goes on. It ends when its cell is
//!   finalized (or a new writer owns the cell), or at a stop or a park
//!   close, after one last attempt. The count of these items is at most
//!   the count of open handles. A request of the same inode that waits
//!   behind it keeps its own wait (D-01): it never runs before the release,
//!   and it ends with EIO after `stall_limit` with no store progress (or at
//!   its deadline), as a head does. A release of another handle of the
//!   inode that waits behind it is endless too: it has no caller that
//!   waits, so it stays parked and runs in its turn (review CR-02).
//! - Unmount. [`RetryPark::close_and_drain`] runs every item until it is done
//!   or given up, then joins the thread. The close makes an endless item due
//!   at once: it gets one last attempt and ends, so the drain ends. `MountedFs::destroy` calls it after the
//!   pool drain. The wait aborts only after `DRAIN_WAIT` with no progress of the
//!   mount (`pool::Progress`; the retry thread ticks after each attempt).
//! - Panic. The thread name has the prefix `slicefs-retry-`, which
//!   `pool::install_abort_hook` treats as a request thread.
//!
//! Hand-back: the first attempt runs on the request thread. A put of that
//! attempt can wait for a free upload slot. After [`SLOT_YIELD`] (10 s) the
//! put gives the busy result, and the request is parked. Each parked attempt
//! has the same hand-back. This time counts in the `Patience` of the request.
//! Only a caller with a park hands back: write, flush, fsync and release
//! (D-07). The flusher, a commit, a truncate and replay have no park: they
//! wait by the rule of the engine.
//!
//! Two layers. [`RetryPark`] has no fuser type and no file system: its items are
//! `Box<dyn Parked>`. It is built on `chunk_store::sync::raw`, so the loom models
//! at the end of this file run the real code. [`retry_or_park`] is the layer that
//! knows the file system; it builds the items. A loom run has no real time: the
//! pauses and limits are not modeled there, and every item is due at once.
//!
//! The park runs on the clock of the mount (Phase 45, VT-01): the due times,
//! the stall limit, the waits and the no-progress watch of the drain read
//! the clock that `RetryPark::start` got. The retry thread is a tracked loop
//! of that clock, so a test that moves a manual clock waits for its passes.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use storage_engine::{Clock, LoopTrack, SliceScope};

use chunk_store::sync::raw::atomic::{AtomicUsize, Ordering};
use chunk_store::sync::raw::thread::JoinHandle;
use chunk_store::sync::raw::{Condvar, Mutex, MutexGuard, PoisonError};

use crate::filesystem::{clear_store_busy, take_store_busy, SliceFsFilesystem};
use crate::handlers::{EmptyResult, Fails, WriteResult};
use crate::pool::{self, Progress, Verdict, Watch, DRAIN_WAIT, QUEUE_BYTES};
use crate::request::{Deadline, Patience, Verdict as WaitVerdict, NO_PART};

/// The first pause between two attempts of a parked item.
pub const PAUSE_MIN: Duration = Duration::from_millis(50);
/// The longest pause between two attempts (the pause doubles for each one).
pub const PAUSE_MAX: Duration = Duration::from_secs(1);

/// A waiter wakes at least this often.
const WAIT_SLICE: Duration = Duration::from_secs(1);

/// The result of one attempt of a parked item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The item is complete (its reply is sent): remove it.
    Done,
    /// The store was busy: try again after a pause.
    Busy,
}

/// One request that waits for a busy store.
pub trait Parked: Send {
    /// One attempt. On `Step::Done` it has sent the reply (it ran its `done`).
    /// It runs on the retry thread with no park lock held.
    fn attempt(&mut self) -> Step;
    /// End the request with EIO (a limit passed, or the park is closed). It
    /// sends the reply (an endless item replied before it was parked: it
    /// only prints). It is called at most once, and never after `Done`.
    fn give_up(self: Box<Self>);
    /// The inode of the request: the queue key.
    fn ino(&self) -> u64;
    /// The payload bytes that the item owns (0 for flush and fsync).
    fn weight(&self) -> usize;
    /// True for an item with no time end (a release, D-06): no caller waits
    /// for its reply. The stall limit does not end it: at each stall period
    /// with no progress it counts `busy_limit` once, prints one line, and
    /// goes on. Only a stop or a park close ends it, after one last attempt.
    fn endless(&self) -> bool {
        false
    }
}

/// One item in the park, with its timing.
pub struct Item {
    /// `None` while the retry thread runs its attempt (the item stays queued).
    p: Option<Box<dyn Parked>>,
    ino: u64,
    weight: usize,
    /// [`Parked::endless`] of the item.
    endless: bool,
    /// The first time that the next attempt may start (on the park clock).
    due: Duration,
    /// The pause after the next busy attempt.
    pause: Duration,
    /// The wait of the request: stall limit, sliding deadline, stop flag
    /// (`None`: the item never ends by time, as in the loom models).
    patience: Option<Patience>,
}

impl Item {
    /// An item for `p` with the `Patience` of its request, started before
    /// its first attempt. The park sets its due time.
    pub(crate) fn new(p: Box<dyn Parked>, wait: Option<Patience>) -> Item {
        let (ino, weight, endless) = (p.ino(), p.weight(), p.endless());
        Item { p: Some(p), ino, weight, endless, due: Duration::ZERO, pause: PAUSE_MIN, patience: wait }
    }

    /// The deadline of the request of the item, if any.
    fn deadline(&self) -> Option<Deadline> {
        self.patience.as_ref().and_then(Patience::deadline)
    }

    /// One check of the `Patience` of the item (`Wait` when it has none).
    fn check(&mut self) -> WaitVerdict {
        self.patience.as_mut().map_or(WaitVerdict::Wait, |p| p.check(NO_PART))
    }

    /// End the item with EIO.
    fn give_up(mut self) {
        if let Some(p) = self.p.take() {
            p.give_up();
        }
    }
}

struct State {
    /// The queue of each inode that has parked items. The head is the only
    /// item that runs. A BTreeMap, so the order of the scan is the same in each
    /// run (the loom models need that).
    queues: BTreeMap<u64, VecDeque<Item>>,
    /// The payload bytes of all items.
    bytes: usize,
    closed: bool,
    /// The retry thread has ended.
    exited: bool,
}

struct Shared {
    st: Mutex<State>,
    /// The retry thread waits on it.
    wake: Condvar,
    /// A request that waits for space waits on it.
    space: Condvar,
    /// `close_and_drain` waits on it.
    ended: Condvar,
    /// The items in the park: 0 is the lock-free fast path of `park_behind`.
    count: AtomicUsize,
    progress: Arc<Progress>,
    /// The clock of the park (the clock of the mount).
    clock: Arc<dyn Clock>,
    /// The track of the retry thread on `clock`, if the clock tracks loops.
    /// The thread owns the track; this is only a handle to it, so that a
    /// thread that gives the loop work can tell the clock (see `has_work`).
    /// A std mutex: it is not in a loom model (a loom run has no track).
    track: std::sync::Mutex<Option<std::sync::Weak<dyn LoopTrack>>>,
    /// The tracks of the requests that wait for space now (see
    /// `space_freed`). A std mutex, as `track`.
    space_tracks: std::sync::Mutex<Vec<std::sync::Weak<dyn LoopTrack>>>,
    pause_min: Duration,
    pause_max: Duration,
    max_bytes: usize,
    /// The busy-source counters of the mounted file system
    /// (`SliceFsFilesystem::busy_counters`): the park counts the exits that
    /// no file system handle sees (the wait for space in `admit`). Start the
    /// park of a mount with `RetryPark::start_for_fs`, so this is the set of
    /// the file system.
    busy: Arc<storage_engine::BusyCounters>,
    /// The waits of requests for space (a test reads it).
    #[cfg(test)]
    space_waits: std::sync::atomic::AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tell the clock that the retry thread has work now (an item was parked,
    /// or the park closed). Call it with the state lock held, before the
    /// notify. A clock that a test moves then waits for the pass of the loop:
    /// without it, the loop shows as "waits for an event" until the woken
    /// thread runs, and a test can move the clock past the due time of the
    /// item before the thread looks at it.
    fn has_work(&self) {
        let track = self.track.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(std::sync::Weak::upgrade);
        if let Some(t) = track {
            t.runs();
        }
    }

    /// Tell the clock that the requests that wait for space can run now
    /// (bytes were freed, or the park closed). Call it with the state lock
    /// held, before the notify of `space`, as `has_work`: else a clock that a
    /// test moves sees the waiter as "waits until its deadline" and can run
    /// to that deadline before the woken waiter looks at the park.
    fn space_freed(&self) {
        let tracks = self.space_tracks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        for t in tracks.iter().filter_map(std::sync::Weak::upgrade) {
            t.runs();
        }
    }
}

/// The hand-back of a put that waits for a free upload slot in a request
/// with a park (owner decision 2026-12-23, mount only): after it the put
/// gives the busy result, and the request goes to the park. It is not a
/// config key.
pub const SLOT_YIELD: Duration = Duration::from_secs(10);

/// The park of the requests that wait for a busy store, and its thread.
pub struct RetryPark {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// The hand-back of the slot wait of each attempt (see
    /// [`RetryPark::slot_yield`]).
    slot_yield: Option<Duration>,
}

impl RetryPark {
    /// Start the retry thread `slicefs-retry-0`. `progress` is the record of
    /// the mount (`Pool::progress`, or a new one with no pool): the thread
    /// counts its work in it, so the pool watch and `close_and_drain` see it.
    /// `clock` is the clock of the mount (`SliceFsFilesystem::clock`): the
    /// pauses and all waits of the park are on it.
    /// `busy` is the counter set of the mount (`SliceFsFilesystem::busy_counters`):
    /// the park counts its exits on it.
    pub fn start(progress: Arc<Progress>, clock: Arc<dyn Clock>, busy: Arc<storage_engine::BusyCounters>) -> io::Result<RetryPark> {
        RetryPark::with_limits(progress, clock, PAUSE_MIN, PAUSE_MAX, QUEUE_BYTES, busy)
    }

    /// `start` for the file system of a mount: the clock and the counter set
    /// both come from `fs`, so the park cannot count on another set than the
    /// one that `stats` reads. The mount and `MountedFs::new` start the park
    /// with this.
    pub fn start_for_fs(progress: Arc<Progress>, fs: &SliceFsFilesystem) -> io::Result<RetryPark> {
        RetryPark::start(progress, fs.clock(), fs.busy_counters())
    }

    /// `start` with the pauses and the byte bound of your choice (the tests use
    /// zero pauses and a small bound).
    pub fn with_limits(
        progress: Arc<Progress>,
        clock: Arc<dyn Clock>,
        pause_min: Duration,
        pause_max: Duration,
        max_bytes: usize,
        busy: Arc<storage_engine::BusyCounters>,
    ) -> io::Result<RetryPark> {
        let shared = Arc::new(Shared {
            st: Mutex::new(State { queues: BTreeMap::new(), bytes: 0, closed: false, exited: false }),
            wake: Condvar::new(),
            space: Condvar::new(),
            ended: Condvar::new(),
            count: AtomicUsize::new(0),
            progress,
            clock,
            track: std::sync::Mutex::new(None),
            space_tracks: std::sync::Mutex::new(Vec::new()),
            pause_min,
            pause_max,
            max_bytes,
            busy,
            #[cfg(test)]
            space_waits: std::sync::atomic::AtomicUsize::new(0),
        });
        let s = Arc::clone(&shared);
        // The thread tells when it has its track on the clock: a park that
        // comes after `start` then always finds the track (`has_work`). Not
        // under loom: a model has no track, and a std channel wait would
        // block the model.
        let (started, ready) = std::sync::mpsc::channel::<()>();
        let h = chunk_store::sync::raw::thread::Builder::new()
            .name("slicefs-retry-0".to_string())
            .spawn(move || retry_thread(&s, started))?;
        #[cfg(not(loom))]
        // Err: the thread ended before it sent (a panic); there is no track to wait for.
        let _ = ready.recv();
        #[cfg(loom)]
        drop(ready);
        Ok(RetryPark { shared, thread: Mutex::new(Some(h)), slot_yield: Some(SLOT_YIELD) })
    }

    /// The hand-back that each attempt of a request of this park gives to the
    /// slot wait of the engine (`storage_engine::HandBack`): the first
    /// attempt in [`retry_or_park`] and each parked attempt. A park has
    /// [`SLOT_YIELD`] unless a test changed it.
    pub fn slot_yield(&self) -> Option<Duration> {
        self.slot_yield
    }

    /// This park with the hand-back `y` (for tests).
    #[doc(hidden)]
    pub fn with_slot_yield(mut self, y: Option<Duration>) -> RetryPark {
        self.slot_yield = y;
        self
    }

    /// Wait until the park has room for `weight` bytes, with the state locked.
    /// The wait goes on while the store makes progress (`wait`, the
    /// `Patience` of the request; `None`: only the close ends it). `Err` (the
    /// lock comes back) when the park is closed, at a stop, or when the wait
    /// ends at its limit (`stall_limit` with no progress, or the deadline):
    /// the caller then gives the item up.
    fn admit<'a>(
        &'a self,
        mut st: MutexGuard<'a, State>,
        weight: usize,
        mut wait: Option<&mut Patience>,
    ) -> Result<MutexGuard<'a, State>, MutexGuard<'a, State>> {
        let s = &*self.shared;
        let scope = SliceScope::new(&*s.clock);
        // The track of this wait on a clock that a test moves (none on the
        // system clock), made at the first turn that must wait.
        let mut track: Option<Arc<dyn LoopTrack>> = None;
        loop {
            if st.closed {
                return Err(st);
            }
            // An item with no payload is always admitted; an empty park admits
            // any weight (as `Pool::submit` does).
            if weight == 0 || st.bytes == 0 || st.bytes.saturating_add(weight) <= s.max_bytes {
                return Ok(st);
            }
            // One check for each turn: progress of the store starts the time
            // again and moves the deadline of the request on. The limit
            // (stall or deadline) counts `parked_queue_space`; a stop counts
            // nothing. A turn ends at least once a `WAIT_SLICE`.
            match wait.as_deref_mut().map_or(WaitVerdict::Wait, |p| p.check(NO_PART)) {
                WaitVerdict::Wait => {}
                WaitVerdict::Stopped => return Err(st),
                WaitVerdict::Deadline | WaitVerdict::Stalled => {
                    s.busy.parked_queue_space.fetch_add(1, Ordering::Relaxed);
                    return Err(st);
                }
            }
            let left = wait.as_deref().map_or(WAIT_SLICE, Patience::left);
            if track.is_none() {
                track = self.space_track();
            }
            if let Some(t) = &track {
                // With no `Patience` the wait is for an event only.
                t.waits(wait.is_some().then(|| s.clock.now().saturating_add(left)));
            }
            #[cfg(test)]
            s.space_waits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            st = s.space.wait_timeout(st, scope.slice(left).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
            if let Some(t) = &track {
                t.runs();
            }
        }
    }

    /// A track on the park clock for a request that waits for space, if the
    /// clock tracks loops (a test clock). It is listed for `space_freed`, and
    /// its wake notifies `space` under the state lock, so a wait that reaches
    /// its end on the clock looks at once. The caller holds the state lock.
    fn space_track(&self) -> Option<Arc<dyn LoopTrack>> {
        let t: Arc<dyn LoopTrack> = self.shared.clock.track("a wait for park space").map(Arc::from)?;
        let shared = Arc::downgrade(&self.shared);
        t.on_due(Arc::new(move || {
            if let Some(s) = shared.upgrade() {
                let _st = s.lock();
                s.space.notify_all();
            }
        }));
        let mut tracks = self.shared.space_tracks.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        tracks.retain(|w| w.strong_count() > 0);
        tracks.push(Arc::downgrade(&t));
        Some(t)
    }

    /// Put `item` at the end of its inode queue. The caller holds the lock.
    fn push(&self, st: &mut State, item: Item) {
        st.bytes += item.weight;
        self.shared.count.fetch_add(1, Ordering::SeqCst);
        st.queues.entry(item.ino).or_default().push_back(item);
    }

    /// Park `item` after its first attempt met a busy store: its next attempt
    /// is one `pause_min` from now. When the park is full this waits for space
    /// (at most to the deadline of the item); when the park is closed, or the
    /// deadline passes, the item ends with EIO at once.
    pub fn park(&self, mut item: Item) {
        let s = &*self.shared;
        item.due = s.clock.now().saturating_add(s.pause_min);
        item.pause = s.pause_min.saturating_mul(2).min(s.pause_max);
        match self.admit(s.lock(), item.weight, item.patience.as_mut()) {
            Ok(mut st) => {
                self.push(&mut st, item);
                s.has_work();
                drop(st);
                s.wake.notify_one();
            }
            Err(st) => {
                drop(st);
                item.give_up();
            }
        }
    }

    /// If `ino` has parked items, put the item that `make` builds behind them
    /// and return true; else return false and do not call `make`. The item
    /// makes its first attempt on the retry thread, when it is the head. The
    /// byte bound and the end of the wait are as for `park`.
    pub fn park_behind(&self, ino: u64, make: impl FnOnce() -> Item) -> bool {
        let s = &*self.shared;
        if s.count.load(Ordering::SeqCst) == 0 {
            return false;
        }
        if !s.lock().queues.contains_key(&ino) {
            return false;
        }
        // The copy of the payload is made with no lock held.
        let mut item = make();
        debug_assert_eq!(item.ino, ino, "the item is for another inode");
        item.due = s.clock.now();
        item.pause = s.pause_min;
        match self.admit(s.lock(), item.weight, item.patience.as_mut()) {
            Ok(mut st) => {
                // The queue may have ended while this waited: the item then
                // starts a new one and is its head.
                self.push(&mut st, item);
                s.has_work();
                drop(st);
                s.wake.notify_one();
            }
            Err(st) => {
                drop(st);
                item.give_up();
            }
        }
        true
    }

    /// The items in the park now.
    pub fn len(&self) -> usize {
        self.shared.count.load(Ordering::SeqCst)
    }

    /// True when no item is in the park.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Close the park, run every item until it is done or given up (the same
    /// rules as before the close), and join the thread. The wait aborts only
    /// when `limit` has passed with no progress of the mount (`Progress`):
    /// then `Err` has the number of items left. A second call is quick: the
    /// thread has already ended.
    pub fn close_and_drain(&self, limit: Duration) -> Result<(), usize> {
        let s = &*self.shared;
        let (mut watch, _) = Watch::start(&*s.clock, &s.progress);
        let mut st = s.lock();
        close(s, &mut st);
        s.wake.notify_all();
        s.space.notify_all();
        let scope = SliceScope::new(&*s.clock);
        while !st.exited {
            let (verdict, at) = watch.check_now(&*s.clock, &s.progress, limit);
            if verdict == Verdict::Abort {
                return Err(st.queues.values().map(VecDeque::len).sum());
            }
            st = s.ended.wait_timeout(st, scope.slice(watch.left(at, limit)).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0;
        }
        drop(scope);
        drop(st);
        // The thread is at its end, so the join returns at once.
        if let Some(h) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = h.join();
        }
        Ok(())
    }

    /// The deadlines of the items in the park (a test reads them).
    #[cfg(test)]
    pub(crate) fn deadlines(&self) -> Vec<Option<Deadline>> {
        self.shared.lock().queues.values().flatten().map(Item::deadline).collect()
    }

    /// The payload bytes in the park (a test reads them).
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> usize {
        self.shared.lock().bytes
    }

    /// The number of waits for space so far (a test reads it).
    #[cfg(test)]
    pub(crate) fn space_waits(&self) -> usize {
        self.shared.space_waits.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for RetryPark {
    /// A park that was not drained (the mount failed before the session took
    /// the file system): close it and join the thread, with the limit
    /// `DRAIN_WAIT`. At the limit, print one line and leave the thread.
    fn drop(&mut self) {
        if let Err(left) = self.close_and_drain(DRAIN_WAIT) {
            eprintln!("[retry] {left} parked request(s) not finished {} s after the park was dropped", DRAIN_WAIT.as_secs());
        }
    }
}

/// Sets `exited` and wakes `close_and_drain`, also when the thread panics.
struct Exit<'a>(&'a Shared);

impl Drop for Exit<'_> {
    fn drop(&mut self) {
        let mut st = self.0.lock();
        st.exited = true;
        drop(st);
        self.0.ended.notify_all();
    }
}

/// The retry thread.
fn retry_thread(s: &Shared, started: std::sync::mpsc::Sender<()>) {
    // As on the workers and the flusher: a cell or stripe lock taken outside
    // the commit gate panics (debug builds; a no-op in a release build).
    chunk_store::sync::rank::require_gate(true);
    let _exit = Exit(s);
    // Its store work and its ticks count as progress of the mount.
    pool::with_current_progress(&s.progress, || retry_loop(s, started));
}

/// Run one attempt, in the scope of the deadline of its request and in the
/// stop rule (`storage_engine::StopEnds`, Phase 73.1 D-06): a wait of the
/// attempt for an upload slot ends at its next turn when the stop flag of
/// the store is set, with a non-busy error, so the attempt ends (EIO for a
/// request; a release keeps its dirty cell for the final commit). Both
/// scopes end with the attempt, so none stays on the retry thread.
fn run_attempt(p: &mut dyn Parked, deadline: Option<Deadline>) -> Step {
    #[cfg(not(loom))]
    let _scope = crate::request::RequestScope::enter_until(deadline);
    #[cfg(not(loom))]
    let _stop_ends = storage_engine::StopEnds::enter();
    #[cfg(loom)]
    let _ = deadline;
    let step = p.attempt();
    pool::tick();
    step
}

/// The head of the queue that is due first, if one is due at `at`: its inode.
/// A head whose attempt runs has no box and is not chosen (one thread runs the
/// attempts, so there is none when this looks; the check is for clarity). A
/// head whose stop flag is set is due at once: it gets its last attempt now,
/// with no wait for the clock. After the close of the park an endless head
/// is due at once too: it gets its last attempt (D-06), so the drain ends.
/// Under loom an endless head waits for the close after a busy attempt
/// (`WAITS_FOR_CLOSE`): a model has no time, so its pause has no end.
fn pick(st: &State, at: Duration) -> Option<u64> {
    st.queues
        .iter()
        .filter_map(|(ino, q)| {
            let h = q.front()?;
            h.p.as_ref()?;
            let stopped = h.patience.as_ref().is_some_and(Patience::stopped);
            let closed = h.endless && st.closed;
            let due = if cfg!(loom) { h.due != WAITS_FOR_CLOSE } else { h.due <= at };
            (stopped || closed || due).then_some((*ino, h.due))
        })
        .min_by_key(|&(_, due)| due)
        .map(|(ino, _)| ino)
}

/// The due time of an endless head under loom after a busy attempt: it
/// waits for the close of the park (see `pick`).
const WAITS_FOR_CLOSE: Duration = Duration::MAX;

/// The time to the earliest due head, if no head is due now. Behind an
/// endless head the end of the wait of each queued item that is not endless
/// counts too (see `expire_behind_endless`), so the retry thread looks at
/// its stall limit.
fn next_due(st: &State, at: Duration) -> Option<Duration> {
    let heads = st.queues.values().filter_map(|q| q.front()).map(|h| h.due.saturating_sub(at));
    let behind = st
        .queues
        .values()
        .filter(|q| q.front().is_some_and(|h| h.endless))
        .flat_map(|q| q.iter().skip(1))
        .filter(|i| !i.endless)
        .filter_map(|i| i.patience.as_ref().map(Patience::left));
    heads.chain(behind).min()
}

/// The items that wait behind an endless head (a parked release, D-06)
/// keep their own wait (D-01): only the head runs, so each one is checked
/// here. An endless item behind the head (the release of another handle of
/// the inode) is not checked: it ends only as the head does. An item whose wait ended (`stall_limit` with no store progress, or
/// its deadline) is taken out of its queue, counts its exit as at the head
/// (`count_exit`), and is returned to be given up with no lock held. The
/// order per inode holds: an item behind the head never runs before it. A
/// stop is not an end here: the head gets its last attempt first, then the
/// next item is the head. The caller holds the lock.
fn expire_behind_endless(s: &Shared, st: &mut State) -> Vec<Item> {
    let mut ended = Vec::new();
    for q in st.queues.values_mut() {
        if !q.front().is_some_and(|h| h.endless) {
            continue;
        }
        let mut i = 1;
        while i < q.len() {
            // An endless item (the release of another handle of the inode)
            // has no caller that waits: its wait does not end it here. It
            // runs in its turn, after the head (review CR-02).
            if q[i].endless {
                i += 1;
                continue;
            }
            let v = q[i].check();
            if matches!(v, WaitVerdict::Deadline | WaitVerdict::Stalled) {
                count_exit(&s.busy, v);
                ended.push(q.remove(i).expect("an item behind the head"));
            } else {
                i += 1;
            }
        }
    }
    for item in &ended {
        st.bytes -= item.weight;
        s.count.fetch_sub(1, Ordering::SeqCst);
    }
    if !ended.is_empty() {
        s.space_freed();
    }
    ended
}

/// Close the park (the caller holds the lock): no new item is admitted, and
/// the retry thread and the requests that wait for space are told so on a
/// clock that a test moves (`has_work`, `space_freed`) before the caller
/// notifies them. A function of its own, so a test can run it under the
/// lock and see the clock state (review WR-03).
fn close(s: &Shared, st: &mut State) {
    st.closed = true;
    s.has_work();
    s.space_freed();
}

/// Remove the head of the queue of `ino` (the caller holds the lock) and give
/// the next item its turn. Frees the bytes of the head.
fn pop_head(s: &Shared, st: &mut State, ino: u64) {
    let q = st.queues.get_mut(&ino).expect("the queue of a running item exists");
    let head = q.pop_front().expect("a running item is the head");
    st.bytes -= head.weight;
    s.space_freed();
    s.count.fetch_sub(1, Ordering::SeqCst);
    match st.queues.get_mut(&ino).and_then(VecDeque::front_mut) {
        // The next item makes its first attempt now.
        Some(next) => next.due = s.clock.now(),
        None => {
            st.queues.remove(&ino);
        }
    }
}

/// Count the exit of a parked request at its limit: `Deadline` counts
/// `request_deadline`, `Stalled` counts `busy_limit` (the deadline wins a
/// tie: `Patience::check` gives it first). A stop counts nothing.
fn count_exit(busy: &storage_engine::BusyCounters, v: WaitVerdict) {
    match v {
        WaitVerdict::Deadline => busy.request_deadline.fetch_add(1, Ordering::Relaxed),
        WaitVerdict::Stalled => busy.busy_limit.fetch_add(1, Ordering::Relaxed),
        WaitVerdict::Wait | WaitVerdict::Stopped => return,
    };
}

/// An endless head (a parked release) at the end of a stall period with no
/// progress: it counts `busy_limit` once, prints one line with its inode,
/// starts its stall period again and stays parked (D-06, D-24).
fn stay_parked(busy: &storage_engine::BusyCounters, head: &mut Item) {
    busy.busy_limit.fetch_add(1, Ordering::Relaxed);
    let limit = head.patience.as_ref().map_or(Duration::ZERO, Patience::limit);
    eprintln!(
        "[{}][FUSE] release of ino={}: the store made no progress for {:.1} s; the release stays parked and goes on",
        crate::util::ts(),
        head.ino,
        limit.as_secs_f64()
    );
    if let Some(p) = head.patience.as_mut() {
        p.restart();
    }
}

/// Remove the head of `ino` and give it up with EIO, with no lock held; then
/// wake the waits for space. It returns the lock.
fn give_up_head<'a>(s: &'a Shared, mut st: MutexGuard<'a, State>, ino: u64, p: Box<dyn Parked>) -> MutexGuard<'a, State> {
    pop_head(s, &mut st, ino);
    drop(st);
    p.give_up();
    s.space.notify_all();
    s.lock()
}

fn retry_loop(s: &Shared, started: std::sync::mpsc::Sender<()>) {
    // A clock that a test moves waits for each pass of this loop (`Clock::track`).
    // The thread owns the track: it ends when this returns.
    let track: Option<Arc<dyn LoopTrack>> = s.clock.track("slicefs-retry-0").map(Arc::from);
    *s.track.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = track.as_ref().map(Arc::downgrade);
    let _ = started.send(());
    drop(started);
    let mut st = s.lock();
    loop {
        let ended = expire_behind_endless(s, &mut st);
        if !ended.is_empty() {
            drop(st);
            for item in ended {
                item.give_up();
            }
            s.space.notify_all();
            st = s.lock();
            continue;
        }
        let at = s.clock.now();
        if let Some(ino) = pick(&st, at) {
            let head = st.queues.get_mut(&ino).and_then(VecDeque::front_mut).expect("the picked head");
            let mut p = head.p.take().expect("the picked head has its box");
            // Before each attempt: progress of the store since the last check
            // moves the deadline of the request on (an item that waited behind
            // another head had no check while it waited). At its limit the
            // item ends with no attempt; a stop still gets one last attempt.
            // An endless item does not end at the stall: it counts it and
            // makes its attempt.
            let before = head.check();
            if before == WaitVerdict::Stalled && head.endless {
                stay_parked(&s.busy, head);
            } else if matches!(before, WaitVerdict::Deadline | WaitVerdict::Stalled) {
                count_exit(&s.busy, before);
                st = give_up_head(s, st, ino, p);
                continue;
            }
            let deadline = head.deadline();
            drop(st);
            let step = run_attempt(&mut *p, deadline);
            st = s.lock();
            match step {
                Step::Done => {
                    pop_head(s, &mut st, ino);
                    drop(st);
                    drop(p);
                    s.space.notify_all();
                    st = s.lock();
                }
                Step::Busy => {
                    let closed = st.closed;
                    let head = st.queues.get_mut(&ino).and_then(VecDeque::front_mut).expect("the running head");
                    let v = head.check();
                    if head.endless && closed {
                        // The last attempt of an endless item at a park
                        // close: it ends, with no count. (A stop ends it in
                        // the arm below, as any item: `Stopped` counts
                        // nothing.)
                        st = give_up_head(s, st, ino, p);
                        continue;
                    }
                    let stays = v == WaitVerdict::Stalled && head.endless;
                    if stays {
                        stay_parked(&s.busy, head);
                    }
                    if v == WaitVerdict::Wait || stays {
                        head.p = Some(p);
                        // The pause ends at the limit at the latest, so the
                        // exit is exact (the check before the next attempt).
                        let left = head.patience.as_ref().map_or(head.pause, Patience::left);
                        head.due = if cfg!(loom) && head.endless {
                            WAITS_FOR_CLOSE
                        } else {
                            s.clock.now().saturating_add(head.pause.min(left))
                        };
                        head.pause = head.pause.saturating_mul(2).min(s.pause_max);
                    } else {
                        // One count per exit; a stop counts nothing.
                        count_exit(&s.busy, v);
                        st = give_up_head(s, st, ino, p);
                    }
                }
            }
            continue;
        }
        if st.closed && st.queues.is_empty() {
            return;
        }
        st = match next_due(&st, at) {
            Some(left) if !cfg!(loom) => {
                if let Some(t) = &track {
                    t.waits(Some(at.saturating_add(left)));
                }
                // A scope for this turn only: the track holds the clock
                // between the turns, and an attempt is not a wait.
                let scope = SliceScope::new(&*s.clock);
                s.wake.wait_timeout(st, scope.slice(left).min(WAIT_SLICE)).unwrap_or_else(PoisonError::into_inner).0
            }
            _ => {
                if let Some(t) = &track {
                    t.waits(None);
                }
                s.wake.wait(st).unwrap_or_else(PoisonError::into_inner)
            }
        };
        if let Some(t) = &track {
            t.runs();
        }
    }
}

// ── The layer that knows the file system ────────────────────────────────────

/// A request result that tells a busy-store failure from other results.
pub trait Retry: Fails + Send + 'static {
    /// True for the result EIO (a busy store gives EIO; the caller also asks
    /// the busy mark of its thread).
    fn is_eio(&self) -> bool;
}

impl Retry for WriteResult {
    fn is_eio(&self) -> bool {
        matches!(self, WriteResult::Error(libc::EIO))
    }
}

impl Retry for EmptyResult {
    fn is_eio(&self) -> bool {
        matches!(self, EmptyResult::Error(libc::EIO))
    }
}

/// One parked request of the file system.
struct Req<R: Retry> {
    fs: Arc<SliceFsFilesystem>,
    what: &'static str,
    ino: u64,
    weight: usize,
    attempt: Box<dyn FnMut() -> R + Send>,
    done: Option<Box<dyn FnOnce(R) + Send>>,
    /// The clock of the park, and the time of the park on it.
    clock: Arc<dyn Clock>,
    parked_at: Duration,
    /// The attempts on the retry thread that ended busy.
    busy: u32,
    /// The hand-back of the park: each attempt runs in its scope.
    slot_yield: Option<Duration>,
}

impl<R: Retry> Req<R> {
    /// Run the reply of the request once, and print the wait time.
    fn finish(&mut self, r: R) {
        let waited = self.clock.now().saturating_sub(self.parked_at);
        eprintln!("[t={}][slow-{}] ino={} busy_wait_ms={}", crate::util::epoch(), self.what, self.ino, waited.as_millis());
        if let Some(done) = self.done.take() {
            done(r);
        }
    }
}

impl<R: Retry> Parked for Req<R> {
    fn attempt(&mut self) -> Step {
        clear_store_busy();
        let r = {
            let _hand_back = storage_engine::HandBack::enter(self.slot_yield);
            (self.attempt)()
        };
        if r.is_eio() && take_store_busy() {
            self.busy += 1;
            self.fs.count_store_busy_retry();
            return Step::Busy;
        }
        self.finish(r);
        Step::Done
    }

    fn give_up(mut self: Box<Self>) {
        eprintln!(
            "[{}][FUSE] {}: the chunk store stayed busy for {:.1} s ({} new tries); it fails with EIO",
            crate::util::ts(),
            self.what,
            self.clock.now().saturating_sub(self.parked_at).as_secs_f64(),
            self.busy
        );
        self.finish(R::fails(libc::EIO));
    }

    fn ino(&self) -> u64 {
        self.ino
    }

    fn weight(&self) -> usize {
        self.weight
    }
}

/// Run one request that may meet a busy store: `first` is its first attempt,
/// on this thread. If it ends in EIO with the busy mark set, the request is
/// parked and this returns; the retry thread then tries `make_retry()`'s
/// closure again and again until the result is not a busy store, or the wait
/// ends (`stall_limit` with no store progress, the request deadline, a stop),
/// then runs `done` with the result (EIO at the end of the wait). The
/// `Patience` of the wait starts here, before the first attempt. `done` sends the reply; it runs once, on this
/// thread or on the retry thread, and holds no lock.
///
/// If the inode has parked requests, this request waits behind them, so
/// `first` does not run on this thread (`make_retry` builds its attempts).
/// `make_retry` and `done` are called only then, so the first attempt on this
/// thread can borrow the payload, with no copy. `weight` is the payload bytes
/// that the parked request owns; `what` names the request in the log.
///
/// Call it inside the `RequestScope` of the request job: the deadline of the
/// request is read here, on the request thread.
#[allow(clippy::too_many_arguments, reason = "the parts of one request; a struct would only move them")]
pub fn retry_or_park<R: Retry>(
    fs: &Arc<SliceFsFilesystem>,
    park: &RetryPark,
    what: &'static str,
    ino: u64,
    weight: usize,
    first: impl FnOnce() -> R,
    make_retry: impl FnOnce() -> Box<dyn FnMut() -> R + Send>,
    done: impl FnOnce(R) + Send + 'static,
) {
    // The times of the park are on its clock (the clock of the mount).
    let clock = Arc::clone(&park.shared.clock);
    let start = clock.now();
    // Before the first attempt (also of a request that queues behind
    // others): the no-progress time of the request counts from here.
    let mut wait = Some(Patience::start(fs.content(), fs.stall_limit(), crate::request::deadline()));
    let build = |wait: Patience, attempt: Box<dyn FnMut() -> R + Send>, done: Box<dyn FnOnce(R) + Send>| {
        let req = Req {
            fs: Arc::clone(fs),
            what,
            ino,
            weight,
            attempt,
            done: Some(done),
            clock: Arc::clone(&clock),
            parked_at: clock.now(),
            busy: 0,
            slot_yield: park.slot_yield(),
        };
        Item::new(Box::new(req), Some(wait))
    };
    let mut parts = Some((make_retry, done));
    let behind = park.park_behind(ino, || {
        let (make_retry, done) = parts.take().expect("built once");
        build(wait.take().expect("built once"), make_retry(), Box::new(done))
    });
    if behind {
        return;
    }
    let (make_retry, done) = parts.take().expect("not built when the park does not take it");
    let mut wait = wait.take().expect("not built when the park does not take it");
    clear_store_busy();
    // The first attempt has the hand-back of the park, as each parked one.
    let r = {
        let _hand_back = storage_engine::HandBack::enter(park.slot_yield());
        first()
    };
    if !(r.is_eio() && take_store_busy()) {
        done(r);
        return;
    }
    fs.count_store_busy_retry();
    let v = wait.check(NO_PART);
    if v != WaitVerdict::Wait {
        // One count per exit, on the set of the file system, as every other
        // site of the request path. A stop counts nothing.
        count_exit(&fs.busy_counters(), v);
        eprintln!(
            "[{}][FUSE] {what}: the chunk store stayed busy for {:.1} s ({v:?}); it fails with EIO",
            crate::util::ts(),
            clock.now().saturating_sub(start).as_secs_f64()
        );
        done(r);
        return;
    }
    eprintln!(
        "[{}][FUSE] {what}: the chunk store is busy (a slow seal or sync); it waits and tries again while the store makes progress",
        crate::util::ts()
    );
    park.park(build(wait, make_retry(), Box::new(done)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize as StdUsize, Ordering as StdOrdering};
    use std::sync::{mpsc, Mutex as StdMutex};
    use std::time::Instant;

    /// How long a test waits for an event before it fails (no wait is
    /// unbounded). Nothing sleeps: the waits yield.
    const BOUND: Duration = Duration::from_secs(60);

    /// Yield until `cond` is true; fail after `BOUND`.
    fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
        let t = Instant::now();
        while !cond() {
            assert!(t.elapsed() < BOUND, "no event: {what}");
            std::thread::yield_now();
        }
    }

    /// A request deadline that has passed: time zero of a clock.
    fn passed_deadline() -> Deadline {
        Deadline::at(Arc::new(storage_engine::SystemClock::default()), Duration::ZERO)
    }

    fn park0(max_bytes: usize) -> RetryPark {
        let clock = Arc::new(storage_engine::SystemClock::default());
        RetryPark::with_limits(Arc::new(Progress::default()), clock, Duration::ZERO, Duration::ZERO, max_bytes, Arc::default()).unwrap()
    }

    /// An item for a test: `busy` busy attempts, then done. It logs its events
    /// in `log` as `(id, event)`, and ends only when `open` is set (a gate for
    /// the tests that hold an item).
    struct Fake {
        id: u32,
        ino: u64,
        weight: usize,
        busy: u32,
        attempts: u32,
        open: Option<Arc<AtomicBool>>,
        log: Arc<StdMutex<Vec<(u32, &'static str)>>>,
        /// [`Parked::endless`] of the item (a parked release).
        endless: bool,
    }

    impl Fake {
        fn new(id: u32, ino: u64, busy: u32, log: &Arc<StdMutex<Vec<(u32, &'static str)>>>) -> Fake {
            Fake { id, ino, weight: 0, busy, attempts: 0, open: None, log: Arc::clone(log), endless: false }
        }
    }

    impl Parked for Fake {
        fn attempt(&mut self) -> Step {
            self.log.lock().unwrap().push((self.id, "attempt"));
            self.attempts += 1;
            let held = self.open.as_ref().is_some_and(|o| !o.load(StdOrdering::SeqCst));
            if self.attempts <= self.busy || held {
                return Step::Busy;
            }
            self.log.lock().unwrap().push((self.id, "done"));
            Step::Done
        }
        fn give_up(self: Box<Self>) {
            self.log.lock().unwrap().push((self.id, "give_up"));
        }
        fn ino(&self) -> u64 {
            self.ino
        }
        fn weight(&self) -> usize {
            self.weight
        }
        fn endless(&self) -> bool {
            self.endless
        }
    }

    fn item(f: Fake) -> Item {
        Item::new(Box::new(f), None)
    }

    fn events(log: &Arc<StdMutex<Vec<(u32, &'static str)>>>, kind: &str) -> Vec<u32> {
        log.lock().unwrap().iter().filter(|(_, e)| *e == kind).map(|(i, _)| *i).collect()
    }

    fn drain(park: &RetryPark) {
        park.close_and_drain(Duration::from_secs(30)).expect("the park drains");
    }

    #[test]
    fn a_busy_then_ok_item_completes_once_on_the_retry_thread() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(1 << 20);
        park.park(item(Fake::new(1, 7, 2, &log)));
        drain(&park);
        assert_eq!(events(&log, "attempt"), vec![1, 1, 1], "two busy attempts and one that is done");
        assert_eq!(events(&log, "done"), vec![1]);
        assert!(events(&log, "give_up").is_empty());
        assert!(park.is_empty());
    }

    #[test]
    fn two_items_of_one_inode_complete_in_park_order() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(1 << 20);
        // The head is busy until it is opened, so the second is queued behind it.
        let open = Arc::new(AtomicBool::new(false));
        let mut head = Fake::new(1, 7, 0, &log);
        head.open = Some(Arc::clone(&open));
        park.park(item(head));
        let second = park.park_behind(7, || item(Fake::new(2, 7, 0, &log)));
        assert!(second, "the inode has a queue");
        assert!(!park.park_behind(8, || panic!("another inode has no queue")), "no queue for inode 8");
        open.store(true, StdOrdering::SeqCst);
        drain(&park);
        assert_eq!(events(&log, "done"), vec![1, 2]);
    }

    #[test]
    fn an_item_behind_a_head_makes_no_attempt_before_the_head_is_done() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(1 << 20);
        let open = Arc::new(AtomicBool::new(false));
        let mut head = Fake::new(1, 7, 0, &log);
        head.open = Some(Arc::clone(&open));
        park.park(item(head));
        assert!(park.park_behind(7, || item(Fake::new(2, 7, 0, &log))));
        // The head makes at least three attempts (all busy) while item 2 waits.
        wait_until("three attempts of the head", || events(&log, "attempt").len() >= 3);
        assert!(!events(&log, "attempt").contains(&2), "item 2 ran before the head was done");
        open.store(true, StdOrdering::SeqCst);
        drain(&park);
        let all = log.lock().unwrap().clone();
        let head_done = all.iter().position(|e| *e == (1, "done")).unwrap();
        let second_first = all.iter().position(|(i, e)| *i == 2 && *e == "attempt").unwrap();
        assert!(head_done < second_first, "item 2 made its first attempt after the head was done: {all:?}");
    }

    #[test]
    fn an_item_gives_up_when_its_limit_has_passed() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(1 << 20);
        // A stall limit of zero: the item has stalled at once.
        let stalled = Patience::start(fs.content(), Duration::ZERO, None);
        park.park(Item::new(Box::new(Fake::new(1, 7, u32::MAX, &log)), Some(stalled)));
        // An item with a passed deadline too.
        let late = Patience::start(fs.content(), Duration::from_secs(3600), Some(passed_deadline()));
        park.park(Item::new(Box::new(Fake::new(2, 8, u32::MAX, &log)), Some(late)));
        drain(&park);
        let mut gave = events(&log, "give_up");
        gave.sort_unstable();
        assert_eq!(gave, vec![1, 2], "each item gave up once");
        assert!(events(&log, "done").is_empty());
        // The check before an attempt ends an item whose time is up: no attempt.
        assert!(events(&log, "attempt").is_empty(), "an item past its limit made an attempt");
        // Item 1 ended at its limit, item 2 at its deadline: one count each.
        let c = park.shared.busy.snapshot();
        assert_eq!((c.busy_limit, c.request_deadline, c.parked_queue_space), (1, 1, 0), "one exit counts one source");
    }

    /// An item of `weight` bytes that is held until `open`.
    fn heavy(id: u32, ino: u64, weight: usize, open: &Arc<AtomicBool>, log: &Arc<StdMutex<Vec<(u32, &'static str)>>>) -> Item {
        let mut f = Fake::new(id, ino, 0, log);
        f.weight = weight;
        f.open = Some(Arc::clone(open));
        item(f)
    }

    #[test]
    fn a_park_over_the_byte_bound_waits_until_bytes_are_freed() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = Arc::new(park0(10));
        let open = Arc::new(AtomicBool::new(false));
        park.park(heavy(1, 7, 10, &open, &log));
        assert_eq!(park.bytes(), 10);
        let (p2, l2, o2) = (Arc::clone(&park), Arc::clone(&log), Arc::clone(&open));
        let t = std::thread::spawn(move || {
            // Another inode: the `park` path.
            p2.park(heavy(2, 8, 5, &o2, &l2));
        });
        wait_until("the second park waits for space", || park.space_waits() >= 1);
        assert_eq!(park.bytes(), 10, "the second item is not admitted: the bound holds");
        assert!(!events(&log, "attempt").contains(&2), "the second item did not run");
        open.store(true, StdOrdering::SeqCst);
        t.join().unwrap();
        drain(&park);
        assert_eq!(events(&log, "done"), vec![1, 2]);
        assert_eq!(park.bytes(), 0);
    }

    #[test]
    fn a_park_behind_over_the_byte_bound_waits_until_bytes_are_freed() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = Arc::new(park0(10));
        let open = Arc::new(AtomicBool::new(false));
        park.park(heavy(1, 7, 10, &open, &log));
        let (p2, l2, o2) = (Arc::clone(&park), Arc::clone(&log), Arc::clone(&open));
        let t = std::thread::spawn(move || {
            // The same inode: the `park_behind` path.
            assert!(p2.park_behind(7, || heavy(2, 7, 5, &o2, &l2)));
        });
        wait_until("the second park waits for space", || park.space_waits() >= 1);
        assert_eq!(park.bytes(), 10, "the second item is not admitted: the bound holds");
        open.store(true, StdOrdering::SeqCst);
        t.join().unwrap();
        drain(&park);
        assert_eq!(events(&log, "done"), vec![1, 2]);
    }

    #[test]
    fn a_park_over_the_bound_ends_at_its_deadline_with_give_up() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(10);
        let open = Arc::new(AtomicBool::new(false));
        park.park(heavy(1, 7, 10, &open, &log));
        // The deadline has passed: the item is given up at once, not queued.
        let mut f = Fake::new(2, 8, 0, &log);
        f.weight = 5;
        park.park(Item::new(Box::new(f), Some(Patience::start(fs.content(), Duration::from_secs(3600), Some(passed_deadline())))));
        assert_eq!(events(&log, "give_up"), vec![2]);
        assert_eq!(park.bytes(), 10);
        // The wait for space ended at the deadline: `parked_queue_space`, not `request_deadline`.
        let c = park.shared.busy.snapshot();
        assert_eq!((c.parked_queue_space, c.request_deadline, c.busy_limit), (1, 0, 0));
        open.store(true, StdOrdering::SeqCst);
        drain(&park);
    }

    #[test]
    fn close_and_drain_finishes_every_item() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let park = park0(1 << 20);
        // Three inodes, one head each (busy 0, 1 and 2 times) ...
        let mut taken = Vec::new();
        for id in 0..3u32 {
            park.park(item(Fake::new(id, u64::from(id), id, &log)));
            taken.push(id);
        }
        // ... and a second item for each, behind the head when its queue is
        // still there (else the park does not take it: it is not counted).
        for id in 3..6u32 {
            if park.park_behind(u64::from(id - 3), || item(Fake::new(id, u64::from(id - 3), 1, &log))) {
                taken.push(id);
            }
        }
        drain(&park);
        let mut ended = events(&log, "done");
        ended.extend(events(&log, "give_up"));
        ended.sort_unstable();
        taken.sort_unstable();
        assert_eq!(ended, taken, "every item that the park took ended exactly once");
        assert!(park.is_empty());
        // After the close, a park gives the item up at once.
        park.park(item(Fake::new(100, 1, 0, &log)));
        assert_eq!(events(&log, "give_up"), vec![100]);
        // A closed park counts nothing.
        assert_eq!(park.shared.busy.snapshot().parked_queue_space, 0);
        // A second drain is quick and Ok.
        drain(&park);
    }

    #[test]
    fn the_retry_thread_is_a_request_thread() {
        assert!(pool::REQUEST_THREADS.contains(&"slicefs-retry-"));
        let (tx, rx) = mpsc::channel();
        struct Name(mpsc::Sender<String>);
        impl Parked for Name {
            fn attempt(&mut self) -> Step {
                let _ = self.0.send(std::thread::current().name().unwrap_or("").to_string());
                Step::Done
            }
            fn give_up(self: Box<Self>) {}
            fn ino(&self) -> u64 {
                1
            }
            fn weight(&self) -> usize {
                0
            }
        }
        let park = park0(1 << 20);
        park.park(Item::new(Box::new(Name(tx)), None));
        let name = rx.recv_timeout(BOUND).unwrap();
        assert!(name.starts_with("slicefs-retry-"), "{name}");
        drain(&park);
    }

    /// A parked item makes its first attempt at its due time on a manual
    /// clock: the park tells the clock that the retry thread has work, so an
    /// `advance` that starts right after the park does not move the clock
    /// past the due time before the thread looks at the item.
    #[test]
    fn a_parked_item_runs_at_its_due_time_on_a_manual_clock() {
        let clock = storage_engine::ManualClock::new();
        let park = RetryPark::with_limits(Arc::new(Progress::default()), clock.clone(), PAUSE_MIN, PAUSE_MAX, 1 << 20, Arc::default()).unwrap();
        struct At(Arc<storage_engine::ManualClock>, mpsc::Sender<Duration>);
        impl Parked for At {
            fn attempt(&mut self) -> Step {
                let _ = self.1.send(storage_engine::Clock::now(&*self.0));
                Step::Done
            }
            fn give_up(self: Box<Self>) {}
            fn ino(&self) -> u64 {
                1
            }
            fn weight(&self) -> usize {
                0
            }
        }
        let (tx, rx) = mpsc::channel();
        park.park(Item::new(Box::new(At(clock.clone(), tx)), None));
        clock.advance(Duration::from_secs(1));
        assert_eq!(rx.recv_timeout(BOUND).unwrap(), PAUSE_MIN, "the first attempt runs at its due time");
        drain(&park);
    }

    // ── retry_or_park with a file system ────────────────────────────────────

    use crate::filesystem::mark_store_busy_for_test;
    use crate::request::{self, RequestScope};
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use metadata::wal::{create_wal, WalConfig};
    use tempfile::TempDir;

    fn make_fs(dir: &TempDir) -> Arc<SliceFsFilesystem> {
        let (io, log) = StoreIo::open_on_branch(dir.path()).unwrap();
        let io = Arc::new(std::sync::Mutex::new(io));
        let wal = create_wal(WalConfig::PerOp, log).unwrap();
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(wal);
        Arc::new(SliceFsFilesystem::new(meta, io, Some(dir.path().to_path_buf())))
    }

    #[test]
    fn a_busy_first_attempt_parks_with_the_deadline_of_the_request() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = Arc::new(park0(1 << 20));
        let (tx, rx) = mpsc::channel();
        let _scope = RequestScope::enter(fs.clock(), fs.stall_limit());
        let want = request::deadline();
        assert!(want.is_some());
        // Hold the retry thread's first attempt: it ends busy until `open`.
        let open = Arc::new(AtomicBool::new(false));
        let o2 = Arc::clone(&open);
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            || {
                mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            move || {
                Box::new(move || {
                    if o2.load(StdOrdering::SeqCst) {
                        EmptyResult::Ok
                    } else {
                        mark_store_busy_for_test();
                        EmptyResult::Error(libc::EIO)
                    }
                })
            },
            move |r| tx.send(r).unwrap(),
        );
        assert!(rx.try_recv().is_err(), "the request is parked: no reply yet");
        assert_eq!(park.deadlines(), vec![want], "the parked item has the deadline of the request");
        open.store(true, StdOrdering::SeqCst);
        assert!(matches!(rx.recv_timeout(BOUND).unwrap(), EmptyResult::Ok));
        drain(&park);
    }

    /// A busy first attempt with a stall limit of zero (no request deadline):
    /// the request ends with EIO on its own thread, nothing is parked, and
    /// the park counts one `busy_limit` and no `request_deadline`.
    #[test]
    fn a_busy_first_attempt_past_its_limit_counts_busy_limit() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        fs.test_set_stall_limit(Duration::ZERO);
        let park = park0(1 << 20);
        let (tx, rx) = mpsc::channel();
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            || {
                mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            || Box::new(|| EmptyResult::Ok),
            move |r| tx.send(r).unwrap(),
        );
        assert!(matches!(rx.try_recv().unwrap(), EmptyResult::Error(libc::EIO)), "the request ended with EIO at once");
        assert!(park.is_empty(), "nothing is parked");
        // The exit counts on the set of the file system (the one that `stats`
        // reads), not on the set of the park (`park0` has a set of its own).
        let c = fs.busy_counters().snapshot();
        assert_eq!((c.busy_limit, c.request_deadline, c.parked_queue_space), (1, 0, 0));
        assert_eq!(park.shared.busy.snapshot(), storage_engine::BusySnapshot::default(), "the park set counted nothing");
        drain(&park);
    }

    // ── The park on `Patience` (Plan 69-05) ─────────────────────────────────

    /// A file system on a directory store on a manual clock, the clock, and
    /// a handle on the progress count of the store (+1 is one pack upload
    /// that ended).
    fn manual_fs(dir: &TempDir) -> (Arc<SliceFsFilesystem>, Arc<storage_engine::ManualClock>, Arc<std::sync::atomic::AtomicU64>) {
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let progress = Arc::clone(&store.progress);
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(std::sync::Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
        (fs, manual, progress)
    }

    /// An attempt that meets a busy store.
    fn busy_flush() -> EmptyResult {
        mark_store_busy_for_test();
        EmptyResult::Error(libc::EIO)
    }

    /// Move `manual` in steps of `step` until `cond` is true or `limit` of
    /// the clock has passed; true when `cond` is true. It does not panic, so
    /// a test that fails still empties its park and asserts last.
    fn advance_to(manual: &storage_engine::ManualClock, step: Duration, limit: Duration, mut cond: impl FnMut() -> bool) -> bool {
        let start = storage_engine::Clock::now(manual);
        loop {
            if cond() {
                return true;
            }
            if storage_engine::Clock::now(manual).saturating_sub(start) >= limit {
                return false;
            }
            manual.advance(step);
        }
    }

    /// Review WR-03: a park on the clock of `fs` whose retry thread waits
    /// 1000 s for its first attempt, with a byte bound of 10 and one head of
    /// 10 bytes (inode 7), and a request of 5 bytes (inode 8) with a stall
    /// limit of 10 s that waits for space on a thread. It returns when the
    /// request waits on the clock until 10 s (`next_deadline`).
    fn a_space_waiter_behind_a_full_park(
        fs: &SliceFsFilesystem,
        manual: &storage_engine::ManualClock,
    ) -> (Arc<RetryPark>, std::thread::JoinHandle<()>) {
        const PAUSE: Duration = Duration::from_secs(1000);
        let park = Arc::new(RetryPark::with_limits(Arc::new(Progress::default()), fs.clock(), PAUSE, PAUSE, 10, fs.busy_counters()).unwrap());
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(true)));
        park.park(heavy(1, 7, 10, &open, &log));
        wait_until("the retry thread waits until 1000 s", || manual.next_deadline() == Some(PAUSE));
        let mut f = Fake::new(2, 8, 0, &log);
        f.weight = 5;
        let wait = Patience::start(fs.content(), Duration::from_secs(10), None);
        let p2 = Arc::clone(&park);
        let t = std::thread::spawn(move || p2.park(Item::new(Box::new(f), Some(wait))));
        wait_until("the request waits for space until 10 s", || manual.next_deadline() == Some(Duration::from_secs(10)));
        (park, t)
    }

    /// The end of a test of `a_space_waiter_behind_a_full_park`: wake the
    /// waiter, wait for its thread, move the clock until the park is empty,
    /// then drain it.
    fn end_space_test(manual: &storage_engine::ManualClock, park: &RetryPark, t: std::thread::JoinHandle<()>) {
        park.shared.space.notify_all();
        wait_until("the request that waited for space returned", || t.is_finished());
        t.join().unwrap();
        advance_to(manual, Duration::from_secs(100), Duration::from_secs(2000), || park.is_empty());
        drain(park);
    }

    /// Review WR-03 (the cure of 69-05; M32 was statistical): `pop_head`
    /// frees the bytes and, with the state lock still held, marks the request
    /// that waits for space as running on the clock (`space_freed`): its
    /// stall deadline and its slice leave the deadlines of the clock before
    /// the lock is let go, so a test that moves the clock cannot run to 10 s
    /// before the waiter looks at the park. The test holds the state lock, so
    /// the waiter cannot change anything: the check is deterministic.
    #[test]
    fn freed_bytes_mark_the_space_waiter_running_under_the_state_lock() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let (park, t) = a_space_waiter_behind_a_full_park(&fs, &manual);
        {
            let mut st = park.shared.lock();
            pop_head(&park.shared, &mut st, 7);
            assert_eq!(
                manual.next_deadline(),
                Some(Duration::from_secs(1000)),
                "the waiter runs: only the retry thread waits on the clock (10 s: the waiter still waits)"
            );
        }
        end_space_test(&manual, &park, t);
    }

    /// Review WR-03: the close of the park does the same for the request
    /// that waits for space (and for the retry thread), under the state lock.
    #[test]
    fn the_close_marks_the_space_waiter_running_under_the_state_lock() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let (park, t) = a_space_waiter_behind_a_full_park(&fs, &manual);
        {
            let mut st = park.shared.lock();
            close(&park.shared, &mut st);
            assert_eq!(manual.next_deadline(), None, "the waiter and the retry thread run: no wait on the clock (10 s: the waiter still waits)");
        }
        park.shared.wake.notify_all();
        end_space_test(&manual, &park, t);
    }

    /// Move the clock until the park is empty (each item ends at its limit),
    /// then drain it.
    fn empty_on(manual: &storage_engine::ManualClock, park: &RetryPark) {
        advance_to(manual, Duration::from_secs(1), Duration::from_secs(600), || park.is_empty());
        drain(park);
    }

    /// A parked item that stays busy (no scope, no progress) gives up at
    /// exactly the stall limit after its first attempt began: its last pause
    /// is cut to the time left, so the exit is not late by up to `PAUSE_MAX`.
    #[test]
    fn a_parked_item_gives_up_at_exactly_its_stall_limit() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let limit = Duration::from_secs(10);
        fs.test_set_stall_limit(limit);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let before = fs.busy_counters().snapshot();
        let (tx, rx) = mpsc::channel();
        let clock = fs.clock();
        retry_or_park(&fs, &park, "flush", 9, 0, busy_flush, || Box::new(busy_flush), move |r| tx.send((r, clock.now())).unwrap());
        let mut got = None;
        advance_to(&manual, Duration::from_millis(10), 2 * limit, || {
            got = got.take().or_else(|| rx.try_recv().ok());
            got.is_some()
        });
        let counted = fs.busy_counters().snapshot();
        empty_on(&manual, &park);
        let (r, at) = got.expect("the parked item gave up");
        assert!(matches!(r, EmptyResult::Error(libc::EIO)), "{r:?}");
        assert_eq!(at, limit, "the item gives up at exactly its stall limit");
        assert_eq!(counted, storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "one busy_limit");
    }

    /// A busy first attempt that took longer than the stall limit: the
    /// `Patience` of the request started before that attempt, so the request
    /// ends with EIO on its own thread at once, nothing is parked, and it
    /// counts one `busy_limit`.
    #[test]
    fn a_busy_first_attempt_that_took_the_stall_limit_gives_up_at_once() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        fs.test_set_stall_limit(Duration::from_secs(60));
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let before = fs.busy_counters().snapshot();
        let (tx, rx) = mpsc::channel();
        let m = manual.clone();
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            move || {
                m.advance(Duration::from_secs(70));
                busy_flush()
            },
            || Box::new(busy_flush),
            move |r| tx.send(r).unwrap(),
        );
        let got = rx.try_recv();
        let parked = park.len();
        let counted = fs.busy_counters().snapshot();
        empty_on(&manual, &park);
        assert!(matches!(got, Ok(EmptyResult::Error(libc::EIO))), "the request ended with EIO at once: {got:?}");
        assert_eq!(parked, 0, "nothing is parked");
        assert_eq!(counted, storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "one busy_limit");
    }

    /// Research pitfall 8: a request queued behind a parked head of the same
    /// inode makes its first attempt only when the head is done. Each request
    /// has a scope (a deadline) of its own. The store makes progress at 50,
    /// 100 and 150 s; the head is done at 170 s. The second request sees that
    /// progress before its attempt, so its deadline moved on: the attempt
    /// runs with a live deadline and completes.
    #[test]
    fn an_item_queued_behind_a_parked_head_keeps_its_deadline_while_the_store_makes_progress() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, progress) = manual_fs(&dir);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let free_at = Duration::from_secs(170);
        let (head_tx, head_rx) = mpsc::channel();
        {
            let _scope = RequestScope::enter(fs.clock(), fs.stall_limit());
            let clock = fs.clock();
            retry_or_park(
                &fs,
                &park,
                "flush",
                5,
                0,
                busy_flush,
                move || Box::new(move || if clock.now() >= free_at { EmptyResult::Ok } else { busy_flush() }),
                move |r| head_tx.send(r).unwrap(),
            );
        }
        let (tx, rx) = mpsc::channel();
        let expired = Arc::new(StdMutex::new(None));
        {
            let _scope = RequestScope::enter(fs.clock(), fs.stall_limit());
            let (e, clock) = (Arc::clone(&expired), fs.clock());
            retry_or_park(
                &fs,
                &park,
                "flush",
                5,
                0,
                busy_flush,
                move || {
                    Box::new(move || {
                        *e.lock().unwrap() = Some(request::remaining().is_some_and(|left| left.is_zero()));
                        EmptyResult::Ok
                    })
                },
                move |r| tx.send((r, clock.now())).unwrap(),
            );
        }
        let queued = park.len();
        let mut got = None;
        advance_to(&manual, Duration::from_secs(1), Duration::from_secs(300), || {
            let now = storage_engine::Clock::now(&*manual);
            if [50, 100, 150].map(Duration::from_secs).contains(&now) {
                progress.fetch_add(1, std::sync::atomic::Ordering::Release);
            }
            got = got.take().or_else(|| rx.try_recv().ok());
            got.is_some()
        });
        let head = head_rx.try_recv();
        empty_on(&manual, &park);
        assert_eq!(queued, 2, "the second request queued behind the head");
        assert!(matches!(head, Ok(EmptyResult::Ok)), "the head is done at {free_at:?}: {head:?}");
        let (r, at) = got.expect("the second request has its reply");
        assert!(matches!(r, EmptyResult::Ok), "the second request got {r:?} at {at:?}");
        assert!(at >= free_at, "the second request ran at {at:?}, before the head was done");
        assert_eq!(*expired.lock().unwrap(), Some(false), "the attempt of the second request ran with a live deadline");
    }

    /// The park of a mount counts on the set of its file system: the park
    /// that `start_for_fs` makes (the mount and `MountedFs::new` use it) has
    /// the same set as `fs.busy_counters()`, so a count of the park (the wait
    /// for space) is a count that `stats` reads.
    #[test]
    fn the_park_of_a_mount_has_the_counter_set_of_its_file_system() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        assert!(Arc::ptr_eq(&park.shared.busy, &fs.busy_counters()), "the park counts on the set of the file system");
        assert!(Arc::ptr_eq(&park.shared.clock, &fs.clock()), "the park is on the clock of the file system");
        drain(&park);
    }

    /// A busy first attempt that ends at the request deadline, on a manual
    /// clock: the attempt takes the 5 s of the request, the stall limit
    /// (60 s) has not passed. The request ends with EIO on its own thread,
    /// nothing is parked, and `request_deadline` counts one on the set of the
    /// file system; no other source counts (review W6).
    #[test]
    fn a_busy_first_attempt_past_the_request_deadline_counts_request_deadline() {
        let dir = TempDir::new().unwrap();
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(std::sync::Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let before = fs.busy_counters().snapshot();
        let (tx, rx) = mpsc::channel();
        let _scope = RequestScope::enter(fs.clock(), Duration::from_secs(5));
        let m = manual.clone();
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            move || {
                m.advance(Duration::from_secs(5));
                mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            || Box::new(|| EmptyResult::Ok),
            move |r| tx.send(r).unwrap(),
        );
        assert!(matches!(rx.try_recv().unwrap(), EmptyResult::Error(libc::EIO)), "the request ended with EIO at once");
        assert!(park.is_empty(), "nothing is parked");
        assert_eq!(fs.busy_counters().snapshot(), storage_engine::BusySnapshot { request_deadline: before.request_deadline + 1, ..before });
        drain(&park);
    }

    #[test]
    fn a_request_with_no_busy_store_replies_on_its_own_thread() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = park0(1 << 20);
        let (tx, rx) = mpsc::channel();
        let me = std::thread::current().id();
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            || EmptyResult::Ok,
            || panic!("no retry is built when the first attempt is done"),
            move |r| tx.send((r, std::thread::current().id())).unwrap(),
        );
        let (r, on) = rx.try_recv().expect("the reply is sent before retry_or_park returns");
        assert!(matches!(r, EmptyResult::Ok));
        assert_eq!(on, me);
        assert!(park.is_empty());
        drain(&park);
    }

    #[test]
    fn a_parked_flush_completes_once() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = park0(1 << 20);
        let (tx, rx) = mpsc::channel();
        let tries = Arc::new(StdUsize::new(0));
        let t2 = Arc::clone(&tries);
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            || {
                mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            move || {
                Box::new(move || {
                    // The second attempt is busy too; the third is Ok. No ranked
                    // lock is held between attempts (the debug assert below).
                    assert!(chunk_store::sync::rank::held().is_empty(), "a lock is held between two attempts");
                    if t2.fetch_add(1, StdOrdering::SeqCst) < 1 {
                        mark_store_busy_for_test();
                        EmptyResult::Error(libc::EIO)
                    } else {
                        EmptyResult::Ok
                    }
                })
            },
            move |r| tx.send(r).unwrap(),
        );
        assert!(matches!(rx.recv_timeout(BOUND).unwrap(), EmptyResult::Ok));
        drain(&park);
        assert_eq!(tries.load(StdOrdering::SeqCst), 2, "two attempts on the retry thread");
        assert!(rx.try_recv().is_err(), "done ran once");
    }

    // ── The hand-back of the park (Plan 70-02, D-10) ────────────────────────

    #[test]
    fn a_park_has_the_hand_back_of_a_mount_by_default() {
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        assert_eq!(park.slot_yield(), Some(SLOT_YIELD), "the park of a mount hands back after SLOT_YIELD");
        let park = park.with_slot_yield(None);
        assert_eq!(park.slot_yield(), None);
        drain(&park);
    }

    /// The first attempt (on the request thread) and each parked attempt (on
    /// the retry thread) run in the hand-back scope of the park; the scope
    /// ends on the request thread when `retry_or_park` returns.
    #[test]
    fn the_first_attempt_and_each_parked_attempt_run_in_the_hand_back_of_the_park() {
        const YIELD: Duration = Duration::from_secs(3);
        let dir = TempDir::new().unwrap();
        let fs = make_fs(&dir);
        let park = park0(1 << 20).with_slot_yield(Some(YIELD));
        let (tx, rx) = mpsc::channel();
        let first = Arc::new(StdMutex::new(Vec::new()));
        let parked = Arc::new(StdMutex::new(Vec::new()));
        let (f2, p2) = (Arc::clone(&first), Arc::clone(&parked));
        retry_or_park(
            &fs,
            &park,
            "flush",
            9,
            0,
            || {
                f2.lock().unwrap().push(storage_engine::HandBack::current());
                mark_store_busy_for_test();
                EmptyResult::Error(libc::EIO)
            },
            move || {
                Box::new(move || {
                    let mut seen = p2.lock().unwrap();
                    seen.push(storage_engine::HandBack::current());
                    // The first parked attempt is busy, the second one is Ok.
                    if seen.len() < 2 {
                        mark_store_busy_for_test();
                        EmptyResult::Error(libc::EIO)
                    } else {
                        EmptyResult::Ok
                    }
                })
            },
            move |r| tx.send(r).unwrap(),
        );
        let after = storage_engine::HandBack::current();
        assert!(matches!(rx.recv_timeout(BOUND).unwrap(), EmptyResult::Ok));
        drain(&park);
        assert_eq!(*first.lock().unwrap(), vec![Some(YIELD)], "the first attempt");
        assert_eq!(*parked.lock().unwrap(), vec![Some(YIELD), Some(YIELD)], "the parked attempts");
        assert_eq!(after, None, "the scope ended on the request thread");
    }

    // ── The endless item of a parked release (Plan 71-06, D-06) ─────────────

    /// An endless item (a parked release) that stays busy until `open` is
    /// set, with its log.
    fn endless_fake(id: u32, ino: u64, open: &Arc<AtomicBool>, log: &Arc<StdMutex<Vec<(u32, &'static str)>>>) -> Fake {
        Fake { open: Some(Arc::clone(open)), endless: true, ..Fake::new(id, ino, 0, log) }
    }

    /// D-06, D-24: an endless item does not end at the stall limit. With no
    /// store progress for three stall periods it counts `busy_limit` once
    /// for each period (3), stays in the park and makes no `give_up`. When
    /// the store is free it completes. M3 (an endless item gives up at
    /// `Stalled`) makes it red.
    #[test]
    fn an_endless_item_survives_the_stall_and_counts_busy_limit_once_per_period() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let limit = Duration::from_secs(10);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let before = fs.busy_counters().snapshot();
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        park.park(Item::new(Box::new(endless_fake(1, 5, &open, &log)), Some(Patience::start(fs.content(), limit, None))));
        // Three periods and a half: the stalls are at about 10 s, 20 s and
        // 30 s (each a step late at most), the next one at about 40 s.
        advance_to(&manual, Duration::from_millis(100), 3 * limit + limit / 2, || false);
        let counted = fs.busy_counters().snapshot();
        let queued = park.len();
        let gave_up = events(&log, "give_up");
        open.store(true, StdOrdering::SeqCst);
        let done = advance_to(&manual, Duration::from_millis(100), limit, || park.is_empty());
        drain(&park);
        assert_eq!(counted, storage_engine::BusySnapshot { busy_limit: before.busy_limit + 3, ..before }, "one busy_limit for each stall period, no other count");
        assert_eq!(queued, 1, "the endless item stays in the park after the stalls");
        assert!(gave_up.is_empty(), "the endless item gave up at a stall");
        assert!(done, "the endless item completes when the store is free");
        assert_eq!(events(&log, "done"), vec![1], "it completes once");
    }

    /// An item for the tests behind an endless head: it logs each event
    /// with the time of the park clock, and is never busy.
    struct Stamped {
        ino: u64,
        clock: Arc<dyn Clock>,
        log: Arc<StdMutex<Vec<(&'static str, Duration)>>>,
    }

    impl Parked for Stamped {
        fn attempt(&mut self) -> Step {
            self.log.lock().unwrap().push(("done", self.clock.now()));
            Step::Done
        }
        fn give_up(self: Box<Self>) {
            self.log.lock().unwrap().push(("give_up", self.clock.now()));
        }
        fn ino(&self) -> u64 {
            self.ino
        }
        fn weight(&self) -> usize {
            0
        }
    }

    /// D-01, D-06 (orchestrator decision (b)): a request that waits behind
    /// an endless head (a parked release) of its inode keeps its own wait.
    /// The head stays busy and the store makes no progress. The item behind
    /// it (a stall limit of 10 s, parked 3 s after the head) makes no
    /// attempt, and gives up at exactly its stall limit, 13 s on the clock,
    /// with one `busy_limit`. The head stays parked; its own stall limit
    /// (an hour) does not pass. Before decision (b) the item waited as long
    /// as the head.
    #[test]
    fn an_item_behind_an_endless_head_ends_at_its_own_stall_limit() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let before = fs.busy_counters().snapshot();
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        park.park(Item::new(Box::new(endless_fake(1, 5, &open, &log)), Some(Patience::start(fs.content(), Duration::from_secs(3600), None))));
        advance_to(&manual, Duration::from_millis(100), Duration::from_secs(3), || false);
        let behind = Arc::new(StdMutex::new(Vec::new()));
        let item = Stamped { ino: 5, clock: fs.clock(), log: Arc::clone(&behind) };
        let wait = Patience::start(fs.content(), Duration::from_secs(10), None);
        assert!(park.park_behind(5, || Item::new(Box::new(item), Some(wait))), "the item waits behind the endless head");
        let ended = advance_to(&manual, Duration::from_millis(100), Duration::from_secs(20), || !behind.lock().unwrap().is_empty());
        let counted = fs.busy_counters().snapshot();
        let queued = park.len();
        open.store(true, StdOrdering::SeqCst);
        advance_to(&manual, Duration::from_millis(100), Duration::from_secs(10), || park.is_empty());
        drain(&park);
        assert!(ended, "the item behind the endless head did not end by its stall limit");
        assert_eq!(*behind.lock().unwrap(), vec![("give_up", Duration::from_secs(13))], "no attempt; give_up at exactly its stall limit");
        assert_eq!(counted, storage_engine::BusySnapshot { busy_limit: before.busy_limit + 1, ..before }, "one busy_limit, for the item behind");
        assert_eq!(queued, 1, "the endless head stays parked");
    }

    /// Review CR-02 (REL-01, D-06): an endless item behind an endless head
    /// of its inode (the release of a second handle behind a parked release)
    /// has no caller that waits, so its stall limit does not end it. Both
    /// stay busy with no store progress for three stall periods and a half:
    /// the item behind is still parked and gives nothing up, and the retry
    /// thread still waits for a time after now (the wait of the item behind
    /// does not wake it at once). When the store is free both complete, in
    /// order. Before the fix the item behind ended at its stall limit with
    /// `give_up`, and its handle stayed open.
    #[test]
    fn an_endless_item_behind_an_endless_head_does_not_end_at_its_stall_limit() {
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let limit = Duration::from_secs(10);
        let park = RetryPark::start_for_fs(Arc::new(Progress::default()), &fs).unwrap();
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        park.park(Item::new(Box::new(endless_fake(1, 5, &open, &log)), Some(Patience::start(fs.content(), limit, None))));
        let behind = Item::new(Box::new(endless_fake(2, 5, &open, &log)), Some(Patience::start(fs.content(), limit, None)));
        assert!(park.park_behind(5, || behind), "the second release waits behind the first one");
        advance_to(&manual, Duration::from_millis(100), 3 * limit + limit / 2, || false);
        let queued = park.len();
        let gave_up = events(&log, "give_up");
        let attempts_of_2 = events(&log, "attempt").iter().filter(|&&i| i == 2).count();
        wait_until("the retry thread waits for a time after now", || manual.next_deadline().is_some());
        open.store(true, StdOrdering::SeqCst);
        let done = advance_to(&manual, Duration::from_millis(100), 2 * limit, || park.is_empty());
        drain(&park);
        assert_eq!(queued, 2, "the endless item behind the endless head stays parked after the stalls");
        assert!(gave_up.is_empty(), "an endless item gave up at a stall: {gave_up:?}");
        assert_eq!(attempts_of_2, 0, "the item behind made an attempt before the head ended");
        assert!(done, "both items complete when the store is free");
        assert_eq!(events(&log, "done"), vec![1, 2], "they complete once each, in order");
    }

    /// D-06: a stop gives an endless item one last attempt at once (no
    /// clock move; its next attempt was 1000 s away), then it ends with
    /// `give_up` and counts nothing.
    #[test]
    fn an_endless_item_gets_one_last_attempt_at_a_stop() {
        const PAUSE: Duration = Duration::from_secs(1000);
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let park = RetryPark::with_limits(Arc::new(Progress::default()), fs.clock(), PAUSE, PAUSE, QUEUE_BYTES, fs.busy_counters()).unwrap();
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        park.park(Item::new(Box::new(endless_fake(1, 5, &open, &log)), Some(Patience::start(fs.content(), Duration::from_secs(3600), None))));
        wait_until("the retry thread waits until 1000 s", || manual.next_deadline() == Some(PAUSE));
        let (at, before) = (storage_engine::Clock::now(&*manual), fs.busy_counters().snapshot());
        fs.stop_flag().stop_own();
        wait_until("the endless item ends at the stop", || park.is_empty());
        let (after, counted) = (storage_engine::Clock::now(&*manual), fs.busy_counters().snapshot());
        drain(&park);
        assert_eq!(*log.lock().unwrap(), vec![(1, "attempt"), (1, "give_up")], "one last attempt, then give_up");
        assert_eq!(after, at, "the stop ended the item with no clock move");
        assert_eq!(counted, before, "a stop counts nothing");
    }

    /// D-06, T-71-12: a park close makes an endless item due at once (its
    /// next attempt was 1000 s away, and the clock does not move): it gets
    /// one last attempt, `give_up` runs once, and `close_and_drain` returns
    /// `Ok`. M5 (a close does not make the item due) makes the drain wait
    /// for the clock: the test ends at its real-time bound.
    #[test]
    fn a_park_close_makes_an_endless_item_due_and_ends_it() {
        const PAUSE: Duration = Duration::from_secs(1000);
        let dir = TempDir::new().unwrap();
        let (fs, manual, _) = manual_fs(&dir);
        let park = Arc::new(RetryPark::with_limits(Arc::new(Progress::default()), fs.clock(), PAUSE, PAUSE, QUEUE_BYTES, fs.busy_counters()).unwrap());
        let (log, open) = (Arc::new(StdMutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        park.park(Item::new(Box::new(endless_fake(1, 5, &open, &log)), None));
        wait_until("the retry thread waits until 1000 s", || manual.next_deadline() == Some(PAUSE));
        let at = storage_engine::Clock::now(&*manual);
        let p2 = Arc::clone(&park);
        let closer = std::thread::spawn(move || p2.close_and_drain(Duration::from_secs(3600)));
        wait_until("close_and_drain did not end: the close must make the endless item due", || closer.is_finished());
        let drained = closer.join().unwrap();
        assert_eq!(drained, Ok(()), "close_and_drain ends");
        assert_eq!(*log.lock().unwrap(), vec![(1, "attempt"), (1, "give_up")], "one last attempt, then give_up once");
        assert_eq!(storage_engine::Clock::now(&*manual), at, "the close ended the item with no clock move");
    }
}

/// loom models of the park (Phase 44.04). Run only with `--cfg loom`
/// (`scripts/safety/model.sh`). loom waits never time out, so a lost wakeup
/// that the 1 s `WAIT_SLICE` hides in production is a deadlock report here.
/// loom cannot see real time: every item is due at once, and the pauses and
/// limits are not modeled.
#[cfg(all(test, loom))]
mod loom_tests {
    use super::*;
    use chunk_store::sync::raw::atomic::AtomicUsize as LoomUsize;

    /// An item that is busy `busy` times, then done. It counts its ends in
    /// `ends[id]` and its completions in the shared log.
    struct Model {
        id: usize,
        ino: u64,
        busy: u32,
        tries: u32,
        ends: Arc<Vec<LoomUsize>>,
        order: Arc<Mutex<Vec<usize>>>,
        /// [`Parked::endless`] of the item (a parked release).
        endless: bool,
    }

    impl Parked for Model {
        fn attempt(&mut self) -> Step {
            self.tries += 1;
            if self.tries <= self.busy {
                return Step::Busy;
            }
            self.ends[self.id].fetch_add(1, Ordering::SeqCst);
            self.order.lock().unwrap().push(self.id);
            Step::Done
        }
        fn give_up(self: Box<Self>) {
            self.ends[self.id].fetch_add(1, Ordering::SeqCst);
        }
        fn ino(&self) -> u64 {
            self.ino
        }
        fn weight(&self) -> usize {
            0
        }
        fn endless(&self) -> bool {
            self.endless
        }
    }

    fn model(id: usize, ino: u64, busy: u32, ends: &Arc<Vec<LoomUsize>>, order: &Arc<Mutex<Vec<usize>>>) -> Item {
        Item::new(
            Box::new(Model { id, ino, busy, tries: 0, ends: Arc::clone(ends), order: Arc::clone(order), endless: false }),
            None,
        )
    }

    fn ends(n: usize) -> Arc<Vec<LoomUsize>> {
        Arc::new((0..n).map(|_| LoomUsize::new(0)).collect())
    }

    const LONG: Duration = Duration::from_secs(3600);

    fn park() -> RetryPark {
        let clock = Arc::new(storage_engine::SystemClock::default());
        RetryPark::with_limits(Arc::new(Progress::default()), clock, Duration::ZERO, Duration::ZERO, 1 << 20, Arc::default()).unwrap()
    }

    /// Two items of one inode: the first is busy once, then done; the second
    /// is parked behind it. The second completes after the first, in every
    /// order of the threads. Threads: main + the retry thread = 2.
    #[test]
    fn loom_retry_one_inode_keeps_order() {
        loom::model(|| {
            let (e, order) = (ends(2), Arc::new(Mutex::new(Vec::new())));
            let p = park();
            p.park(model(0, 7, 1, &e, &order));
            // The queue of inode 7 may already be gone (both items done): the
            // item then starts a new queue. Either way it comes second.
            if !p.park_behind(7, || model(1, 7, 0, &e, &order)) {
                p.park(model(1, 7, 0, &e, &order));
            }
            p.close_and_drain(LONG).expect("drain");
            assert_eq!(*order.lock().unwrap(), vec![0, 1]);
            assert_eq!(e[0].load(Ordering::SeqCst), 1);
            assert_eq!(e[1].load(Ordering::SeqCst), 1);
        });
    }

    /// One thread parks two items while another closes and drains: each item
    /// ends once (done or given up), none is lost, and nothing deadlocks.
    /// Threads: main + the parker + the retry thread = 3. Bound: the
    /// `LOOM_MAX_PREEMPTIONS` of model.sh.
    #[test]
    fn loom_retry_park_races_close_and_drain() {
        loom::model(|| {
            let (e, order) = (ends(2), Arc::new(Mutex::new(Vec::new())));
            let p = Arc::new(park());
            let (p2, e2, o2) = (Arc::clone(&p), Arc::clone(&e), Arc::clone(&order));
            let t = chunk_store::sync::raw::thread::spawn(move || {
                p2.park(model(0, 1, 1, &e2, &o2));
                p2.park(model(1, 2, 0, &e2, &o2));
            });
            p.close_and_drain(LONG).expect("drain");
            t.join().unwrap();
            // The parker may park after the close: the park gives the item
            // up at once. Either way each item ended once.
            p.close_and_drain(LONG).expect("second drain");
            assert_eq!(e[0].load(Ordering::SeqCst), 1);
            assert_eq!(e[1].load(Ordering::SeqCst), 1);
            assert!(p.is_empty());
        });
    }

    /// Two threads park one item each, on two inodes: both complete once.
    /// Threads: main + 2 parkers + the retry thread = 4. Bound: the
    /// `LOOM_MAX_PREEMPTIONS` of model.sh.
    #[test]
    fn loom_retry_two_parkers_two_inodes() {
        loom::model(|| {
            let (e, order) = (ends(2), Arc::new(Mutex::new(Vec::new())));
            let p = Arc::new(park());
            let mut hs = Vec::new();
            for id in 0..2usize {
                let (p2, e2, o2) = (Arc::clone(&p), Arc::clone(&e), Arc::clone(&order));
                hs.push(chunk_store::sync::raw::thread::spawn(move || {
                    p2.park(model(id, id as u64, 1, &e2, &o2));
                }));
            }
            for h in hs {
                h.join().unwrap();
            }
            p.close_and_drain(LONG).expect("drain");
            assert_eq!(e[0].load(Ordering::SeqCst), 1);
            assert_eq!(e[1].load(Ordering::SeqCst), 1);
            assert_eq!(order.lock().unwrap().len(), 2);
        });
    }

    /// D-06, T-71-12: an endless item (a parked release) that is always
    /// busy, and the close of the park. The close and the retry thread
    /// interleave in every order: the item gets its last attempt after the
    /// close (or the attempt that runs at the close is its last), it ends
    /// once with `give_up`, and `close_and_drain` ends. Under loom an
    /// endless item that ended busy waits for the close (`WAITS_FOR_CLOSE`),
    /// so a park close that does not make it due (M5) is a deadlock here.
    /// Threads: main + the retry thread = 2.
    #[test]
    fn loom_close_ends_an_endless_item() {
        loom::model(|| {
            let (e, order) = (ends(1), Arc::new(Mutex::new(Vec::new())));
            let p = park();
            let endless = Model { id: 0, ino: 7, busy: u32::MAX, tries: 0, ends: Arc::clone(&e), order: Arc::clone(&order), endless: true };
            p.park(Item::new(Box::new(endless), None));
            p.close_and_drain(LONG).expect("drain");
            assert_eq!(e[0].load(Ordering::SeqCst), 1, "the endless item ends once");
            assert!(order.lock().unwrap().is_empty(), "an always busy item never completes");
            assert!(p.is_empty());
        });
    }

    /// D-01, D-06: an item that waits behind an endless head (a parked
    /// release) of its inode, and the close of the park. In every order of
    /// the threads the item behind never runs before the head: the head ends
    /// once (its last attempt at the close, then `give_up`), then the item
    /// behind runs and completes once, and `close_and_drain` ends. (A loom
    /// run has no time, so the stall limit of the item behind is not
    /// modeled.) Threads: main + the retry thread = 2.
    #[test]
    fn loom_close_ends_an_endless_head_and_then_runs_the_item_behind_it() {
        loom::model(|| {
            let (e, order) = (ends(2), Arc::new(Mutex::new(Vec::new())));
            let p = park();
            let endless = Model { id: 0, ino: 7, busy: u32::MAX, tries: 0, ends: Arc::clone(&e), order: Arc::clone(&order), endless: true };
            p.park(Item::new(Box::new(endless), None));
            // The head ends only at the close, so its queue is there.
            assert!(p.park_behind(7, || model(1, 7, 0, &e, &order)), "the item waits behind the endless head");
            p.close_and_drain(LONG).expect("drain");
            assert_eq!(e[0].load(Ordering::SeqCst), 1, "the endless head ends once");
            assert_eq!(e[1].load(Ordering::SeqCst), 1, "the item behind ends once");
            assert_eq!(*order.lock().unwrap(), vec![1], "only the item behind completes, after the head ended");
            assert!(p.is_empty());
        });
    }

    /// Review CR-02: an endless item (the release of a second handle) that
    /// waits behind an endless head of its inode, and the close of the park.
    /// In every order of the threads the head ends once (its last attempt at
    /// the close, then `give_up`); then the endless item behind is the head,
    /// is due at the close, runs, and completes once; `close_and_drain`
    /// ends. (A loom run has no time, so the stall limits are not modeled.)
    /// Threads: main + the retry thread = 2.
    #[test]
    fn loom_close_runs_an_endless_item_behind_an_endless_head() {
        loom::model(|| {
            let (e, order) = (ends(2), Arc::new(Mutex::new(Vec::new())));
            let p = park();
            let head = Model { id: 0, ino: 7, busy: u32::MAX, tries: 0, ends: Arc::clone(&e), order: Arc::clone(&order), endless: true };
            p.park(Item::new(Box::new(head), None));
            let behind = Model { id: 1, ino: 7, busy: 0, tries: 0, ends: Arc::clone(&e), order: Arc::clone(&order), endless: true };
            assert!(p.park_behind(7, || Item::new(Box::new(behind), None)), "the second release waits behind the first one");
            p.close_and_drain(LONG).expect("drain");
            assert_eq!(e[0].load(Ordering::SeqCst), 1, "the endless head ends once");
            assert_eq!(e[1].load(Ordering::SeqCst), 1, "the endless item behind ends once");
            assert_eq!(*order.lock().unwrap(), vec![1], "only the item behind completes, after the head ended");
            assert!(p.is_empty());
        });
    }
}
