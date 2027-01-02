//! The dirty-data flusher (Phase 20, LOCK-06).
//!
//! One flusher thread lowers the shared dirty total with steps of the files
//! that have dirty data, so a writer over the budget does not have to pay
//! with steps of its own file. A writer over the budget waits in
//! `SliceFsFilesystem::throttle_write`, before it takes any lock, until the
//! flusher has freed memory or the wait limit passed.
//!
//! Lock rules: the flusher takes the commit gate shared for one step only,
//! never across a wait, and never for two files. It never waits for the
//! step token of a cell with the gate held; it skips that cell. It never
//! takes a cell out of the cell map.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use storage_engine::{LoopTrack, SliceScope};

use crate::filesystem::{FlushCtl, FlushStep, FlushTarget, SliceFsFilesystem, FLUSH_STEP};
use crate::util::ts;

/// The counts of one flusher pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassStats {
    /// Steps tried (skipped ones too); at most one failed try per cell.
    /// A pass with steps but none published is "empty" for the kick
    /// (`FlushCtl::empty_pass`).
    pub steps: u64,
    /// Steps that lowered the cost of their file.
    pub published: u64,
    /// Steps that ran and freed nothing (a dropped result).
    pub drops: u64,
    /// Steps not started (a step in flight, a writer at the cap, retired).
    pub skips: u64,
    /// Steps that failed.
    pub errors: u64,
    /// Steps that met a busy chunk store (not failures; the cell is in a
    /// back-off).
    pub busy: u64,
}

/// Clears `running` when the loop ends (also on a panic) and wakes every
/// throttled writer, so a writer does not wait for a flusher that is gone.
struct Running<'a>(&'a FlushCtl);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::Release);
        chunk_store::sync::rank::require_gate(false);
        // A writer checks `running` under the flags lock (see `notify_freed`).
        self.0.notify_freed();
    }
}

/// The flusher loop on the calling thread (tests run it in a scoped
/// thread): see `flusher_loop`. The loop runs in the stop rule
/// (`storage_engine::StopEnds`, Phase 73.1), as on the flusher thread of
/// `spawn_flusher`: after a stop signal of the store a step that waits for an
/// upload slot ends at its next wait turn (`FlushStep::Stopped`). The scope
/// ends when this returns.
pub fn run_flusher(fs: &SliceFsFilesystem) {
    let _stop_ends = storage_engine::StopEnds::enter();
    flusher_loop(fs.flush_ctl(), || {
        flush_pass(fs);
        true
    });
}

/// The flusher thread of a mount (`slicefs-flusher`), with the loop of
/// `run_flusher`. It holds the flush control block and a `Weak` of the
/// file system: it sleeps with no `Arc` of the file system, upgrades the
/// `Weak` for one pass only, and ends when the upgrade fails or at
/// `stop_flusher`.
///
/// The thread takes its track (`Clock::track`) before this returns. Else a
/// test that moves a `ManualClock` at once after the start can move it
/// before the OS runs the new thread: the clock does not know the flusher
/// yet, so it does not stop for its passes (#489). A thread that ends
/// before its track does not block the return.
///
/// The whole thread runs in the stop rule (`storage_engine::StopEnds`,
/// Phase 73.1 rule 1): after a stop signal of the store, a step that waits
/// for an upload slot ends at its next wait turn, as `FlushStep::Stopped`,
/// and its file keeps its dirty data for the final commit. So
/// `stop_flusher` does not wait behind a slot wait of up to the stall limit.
/// This thread never runs the final commit, so the scope stays for its
/// whole life.
pub fn spawn_flusher(fs: Weak<SliceFsFilesystem>) -> JoinHandle<()> {
    let ctl = fs.upgrade().map(|fs| Arc::clone(fs.flush_ctl()));
    let (ready, tracked) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::Builder::new()
        .name("slicefs-flusher".into())
        .spawn(move || {
            let Some(ctl) = ctl else { return };
            let _stop_ends = storage_engine::StopEnds::enter();
            let track = ctl.clock.track("slicefs-flusher");
            let _ = ready.send(());
            drop(ready);
            tracked_loop(&ctl, track, || match fs.upgrade() {
                Some(fs) => {
                    flush_pass(&fs);
                    true
                }
                None => false,
            });
        })
        .expect("spawn flusher thread");
    // An error: the thread ended before its track.
    let _ = tracked.recv();
    handle
}

/// Wait for the pass interval, a kick or a stop (the first wait comes
/// before the first pass), then run `pass`, until `stop_flusher` or until
/// `pass` returns false. A paused flusher (a test hook) makes no pass.
/// `pub(crate)`: the dirty budget model (`filesystem::loom_tests`) runs it
/// with a pass closure on a flush control block of its own.
pub(crate) fn flusher_loop(ctl: &Arc<FlushCtl>, pass: impl FnMut() -> bool) {
    tracked_loop(ctl, ctl.clock.track("slicefs-flusher"), pass);
}

/// `flusher_loop` with the track of the calling thread (`spawn_flusher`
/// takes it before the spawn returns). A clock that a test moves waits for
/// each pass of this loop (`Clock::track`). The track ends when this
/// returns.
fn tracked_loop(ctl: &Arc<FlushCtl>, track: Option<Box<dyn LoopTrack>>, mut pass: impl FnMut() -> bool) {
    chunk_store::sync::rank::require_gate(true);
    // A kick marks the track as running (`FlushFlags::kick`). The `Weak`
    // fails to upgrade after this returns.
    let track: Option<Arc<dyn LoopTrack>> = track.map(Arc::from);
    if let Some(t) = &track {
        // A clock that a test moves ends the wait below when it passes the
        // deadline, so the wait does not last to the end of its slice (#490).
        // Notify under the flags lock: the loop marks its wait under that
        // lock and keeps it until it waits on `wake`, so no notify is lost.
        let weak = Arc::downgrade(ctl);
        t.on_due(Arc::new(move || {
            if let Some(ctl) = weak.upgrade() {
                let _f = ctl.flags.lock();
                ctl.wake.notify_all();
            }
        }));
    }
    ctl.flags.lock().track = track.as_ref().map(Arc::downgrade);
    ctl.started_ms.store(ctl.now_ms(), Ordering::Relaxed);
    ctl.running.store(true, Ordering::Release);
    let _running = Running(ctl);
    loop {
        let run = {
            let mut f = ctl.flags.lock();
            // The pass interval on the clock of the file system. The wait
            // ends at a stop, at a kick (a resumed flusher is kicked too), or
            // at the deadline. After each wakeup and each slice that ends by
            // time, the loop reads the flags and the clock again: a wakeup
            // with no reason (a late due wake of an earlier deadline) does
            // not end the wait (#797).
            let deadline = ctl.clock.now().saturating_add(Duration::from_millis(ctl.pass_ms.load(Ordering::Relaxed)));
            while !f.stop && !f.kicked {
                let left = deadline.saturating_sub(ctl.clock.now());
                if left.is_zero() {
                    break;
                }
                if let Some(t) = &track {
                    t.waits(Some(deadline));
                }
                // A scope for this turn only: the track holds the clock
                // between the turns.
                let scope = SliceScope::new(&*ctl.clock);
                let _ = ctl.wake.wait_for(&mut f, scope.slice(left));
            }
            if f.stop {
                return;
            }
            f.kicked = false;
            !f.paused
        };
        if let Some(t) = &track {
            t.runs();
        }
        if run && !pass() {
            return;
        }
    }
}

/// One flusher pass (also the entry of the tests), in two modes.
///
/// Budget-full mode: while the shared total is at or above half the
/// budget, or a quiet cell is at or above its own limit, step one
/// candidate: overlays before streams, quiet cells before hot ones, then
/// the largest. Below half the budget only a quiet cell at its limit is a
/// candidate. Idle and expire mode: then step each quiet dirty cell once
/// whose last write is at least the idle time old, or whose dirty data is
/// at least the maximum age old (`FileCell::dirty_since`); later passes go
/// on until the cell is clean. In this mode a stream with pending writes
/// may become an overlay (it is idle or old).
///
/// The hot rule: a cell with a write in the hot window is hot. Below the
/// budget the flusher never steps a hot cell, in any mode; if no quiet
/// candidate is left, the pass ends. It is "never" and not "prefer quiet":
/// at the default values the per-file limit is half the budget, so one
/// busy file at its limit keeps the budget-full mode on, with no other
/// candidate. Every write to an overlay moves its generation, so a step
/// of a file that is written during the step's I/O is dropped; and while
/// the flusher holds the step token, the writer's own limit step is
/// skipped. The writer of a hot file pays with its own limit steps, which
/// keep the file under the hard cap. At or above the budget, hot cells are
/// candidates of the budget-full mode: their writers wait in the throttle,
/// so the step publishes.
///
/// Each step is `FLUSH_STEP` in one gate hold
/// (`SliceFsFilesystem::flush_step`, which calls `free_dirty` on the
/// locked cell); the pick reads only atomics. After each step the
/// throttled writers are woken. A cell whose step freed nothing (skipped,
/// dropped or failed) is not tried again in this pass. A failed step also
/// puts the cell in a back-off (`FlushTarget::note_failed`: 100 ms, doubled
/// for each failure in a row, at most 30 s; a freed step ends it): no pass
/// tries the cell in its back-off, in any mode. A step that meets a busy
/// chunk store (a store wait ended in a busy error, `FlushStep::Busy`, issue
/// #170) is no failure: it gets the same back-off and counts as `busy`, not
/// as an error. A step that met the stop of the store in a wait of the stop
/// rule (`FlushStep::Stopped`, Phase 73.1 D-07) counts nowhere and gets no
/// back-off. A stop of the flusher ends the pass. At
/// its end (`FlushCtl::end_pass`, under the flags lock) the pass records
/// whether no step published although the total
/// was at or above half the budget (`FlushCtl::empty_pass`):
/// then writes below the budget do not kick the flusher until a later
/// pass sets it again. It also records whether it could not free memory
/// (`FlushFlags::pass_stuck`): no step published, and a step failed or the
/// last pick found no candidate at the budget. Then it wakes the throttled
/// writers, which stop their wait (`throttle_write`).
pub fn flush_pass(fs: &SliceFsFilesystem) -> PassStats {
    let ctl = fs.flush_ctl();
    ctl.passes.fetch_add(1, Ordering::Relaxed);
    let mut st = PassStats::default();
    let seq = {
        let mut f = ctl.flags.lock();
        if f.stop {
            return st;
        }
        f.pass_begun += 1;
        f.pass_begun
    };
    // Cells whose step freed nothing in this pass.
    let mut tried: HashSet<u64> = HashSet::new();
    let hot_ms = ctl.hot_ms.load(Ordering::Relaxed);
    let hot = |t: &FlushTarget, now: u64| now.saturating_sub(t.last_write()) < hot_ms;
    // `full` and `at_budget` of the last pick (the one that found no candidate).
    let (mut last_full, mut last_at_budget): (bool, bool);
    loop {
        if ctl.flags.lock().stop {
            return st;
        }
        let (total, budget) = fs.dirty_now();
        let limit = fs.dirty_limit_now();
        let now = ctl.now_ms();
        let (at_budget, full) = (total >= budget, total >= budget / 2);
        (last_full, last_at_budget) = (full, at_budget);
        // A stream with pending writes only when no overlay candidate is
        // left (its writer would lose streaming).
        let Some(target) = fs
            .flush_targets()
            .into_iter()
            .filter(|t| !tried.contains(&t.ino()) && !t.backed_off(now))
            .filter(|t| at_budget || !hot(t, now))
            .filter(|t| full || t.dirty() >= limit)
            .max_by_key(|t| (!t.is_stream(), !hot(t, now), t.dirty()))
        else {
            break;
        };
        step(fs, &target, &mut st, &mut tried);
    }
    let now = ctl.now_ms();
    let idle = ctl.idle_ms.load(Ordering::Relaxed);
    let expire = ctl.expire_ms.load(Ordering::Relaxed);
    for target in fs.flush_targets() {
        if ctl.flags.lock().stop {
            return st;
        }
        if tried.contains(&target.ino()) || hot(&target, now) || target.backed_off(now) {
            continue;
        }
        let since = target.dirty_since();
        let is_idle = now.saturating_sub(target.last_write()) >= idle;
        let is_old = since != 0 && now.saturating_sub(since) >= expire;
        if is_idle || is_old {
            step(fs, &target, &mut st, &mut tried);
        }
    }
    let stuck = st.published == 0 && (st.errors > 0 || st.busy > 0 || last_at_budget);
    ctl.end_pass(seq, st.published == 0 && last_full, stuck);
    st
}

/// One flusher step of `target` (the gate and the cell are released when
/// it returns), then count the result and wake the throttled writers. A
/// step that freed nothing puts the cell in `tried`.
fn step(fs: &SliceFsFilesystem, target: &FlushTarget, st: &mut PassStats, tried: &mut HashSet<u64>) {
    let ctl = fs.flush_ctl();
    let step = fs.flush_step(target, FLUSH_STEP);
    st.steps += 1;
    ctl.steps.fetch_add(1, Ordering::Relaxed);
    let counter = match step {
        FlushStep::Freed(_) => {
            st.published += 1;
            target.note_freed();
            Some(&ctl.published)
        }
        FlushStep::Nothing => {
            st.drops += 1;
            Some(&ctl.drops)
        }
        FlushStep::Skipped => {
            st.skips += 1;
            Some(&ctl.skips)
        }
        // D-07 of Phase 73.1: a step that met the stop of the store is no
        // failure and not busy. No count, no back-off, no line; the file
        // keeps its dirty data for the final commit. The cell goes in
        // `tried` below, so this pass does not pick it again.
        FlushStep::Stopped => None,
        FlushStep::Busy => {
            st.busy += 1;
            // The store is slow (a seal or a sync), not failed: the same
            // back-off as a failure keeps the flusher from adding load to it.
            let ms = target.note_failed(ctl.now_ms());
            eprintln!(
                "[{}][FLUSH] step of ino={} met a busy chunk store (a slow seal or sync); the file keeps its dirty data; next try in {ms} ms",
                ts(),
                target.ino()
            );
            Some(&ctl.busy)
        }
        FlushStep::Failed(e) => {
            st.errors += 1;
            // One line per failure: the back-off limits the rate to one
            // line per cell in each back-off (at most 30 s).
            let ms = target.note_failed(ctl.now_ms());
            eprintln!(
                "[{}][FLUSH] step of ino={} failed (errno {e}); the file keeps its dirty data; next try in {ms} ms",
                ts(),
                target.ino()
            );
            Some(&ctl.errors)
        }
    };
    if let Some(counter) = counter {
        counter.fetch_add(1, Ordering::Relaxed);
    }
    if !matches!(step, FlushStep::Freed(_)) {
        tried.insert(target.ino());
    }
    // Wake the throttled writers after the counts, so a woken writer
    // (and a test that reads the stats) sees this step counted.
    ctl.notify_freed();
}

#[cfg(test)]
mod tests {
    use super::*;
    use metadata::store::DictMetadataStore;
    use metadata::store_io::StoreIo;
    use std::sync::{mpsc, Mutex};
    use std::time::Instant;

    const WAIT: Duration = Duration::from_secs(5);

    fn arc_fs(dir: &std::path::Path) -> Arc<SliceFsFilesystem> {
        let io = Arc::new(Mutex::new(StoreIo::open(dir).unwrap()));
        Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None))
    }

    fn wait_until(limit: Duration, f: impl Fn() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < limit {
            if f() {
                return true;
            }
            // real time: event poll: the start of the flusher thread (no clock drives it)
            std::thread::sleep(Duration::from_millis(10));
        }
        f()
    }

    #[test]
    fn a_spawned_flusher_stops_and_joins() {
        let dir = tempfile::tempdir().unwrap();
        let fs = arc_fs(dir.path());
        fs.start_flusher();
        assert!(wait_until(WAIT, || fs.test_flusher_running()), "the flusher runs");
        let (tx, rx) = mpsc::channel();
        let fs2 = Arc::clone(&fs);
        std::thread::spawn(move || {
            fs2.stop_flusher();
            let _ = tx.send(());
        });
        rx.recv_timeout(WAIT).expect("stop_flusher returns within 5 s (the join ended)");
        assert!(!fs.test_flusher_running(), "no flusher runs after the join");
    }

    /// #489: the flusher thread takes its track before `start_flusher`
    /// returns, so an advance at once after the start stops for the first
    /// pass. Before, the advance could run before the OS ran the new
    /// thread: the clock did not know the flusher and moved past its
    /// passes. This test does not wait for `test_flusher_running`.
    #[test]
    fn an_advance_at_once_after_the_start_waits_for_the_first_pass() {
        let (_dir, manual, fs) = manual_fs();
        fs.start_flusher();
        manual.advance(Duration::from_millis(fs.flush_ctl().pass_ms.load(Ordering::Relaxed)));
        assert_eq!(fs.test_flusher_stats().passes, 1, "the advance waited for the first pass");
        fs.stop_flusher();
    }

    /// #489: a kick marks the flusher as running on the clock, until its
    /// pass ends. Before, the clock saw the woken flusher as "waits for its
    /// timed pass" (one hour away here) until the OS ran it, so an advance
    /// at once after the kick returned before the pass of the kick.
    #[test]
    fn an_advance_at_once_after_a_kick_waits_for_the_pass_of_the_kick() {
        let (_dir, manual, fs) = manual_fs();
        fs.test_set_flush_pass(3_600_000);
        fs.start_flusher();
        // The advance waits until the flusher waits for its timed pass.
        manual.advance(Duration::from_millis(1));
        assert_eq!(fs.test_flusher_stats().passes, 0, "no timed pass in the first ms");
        // A write at the budget kicks the flusher.
        fs.flush_ctl().kick_for(1, 1);
        manual.advance(Duration::from_millis(1));
        assert_eq!(fs.test_flusher_stats().passes, 1, "the advance waited for the pass of the kick");
        fs.stop_flusher();
    }

    /// #797: a wakeup with no reason (no stop, no kick, the deadline not
    /// reached) does not end the wait of the flusher. On a slow host, the
    /// due wake of an `advance` came after the flusher had made its pass
    /// and started the wait for the next one; the flusher then made the
    /// next pass at once.
    #[test]
    fn a_wakeup_with_no_reason_does_not_start_a_pass() {
        let (_dir, manual, fs) = manual_fs();
        fs.test_set_flush_pass(3_600_000);
        fs.start_flusher();
        // The advance waits until the flusher waits for its timed pass.
        manual.advance(Duration::from_millis(1));
        assert_eq!(fs.test_flusher_stats().passes, 0);
        // A late wake: the notify of an earlier deadline. The track is
        // marked as running, so the advance below waits until the flusher
        // waits again or has made a pass.
        {
            let f = fs.flush_ctl().flags.lock();
            f.track.as_ref().and_then(std::sync::Weak::upgrade).expect("the flusher is tracked").runs();
            fs.flush_ctl().wake.notify_all();
        }
        manual.advance(Duration::from_millis(1));
        assert_eq!(fs.test_flusher_stats().passes, 0, "a wakeup with no reason made a pass");
        fs.stop_flusher();
    }

    /// A file system on a new directory store with a `ManualClock`.
    fn manual_fs() -> (tempfile::TempDir, Arc<storage_engine::ManualClock>, Arc<SliceFsFilesystem>) {
        let dir = tempfile::tempdir().unwrap();
        let manual = storage_engine::ManualClock::new();
        let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
        store.clock = manual.clone();
        let cs = chunk_store::ChunkStore::new(store, metadata::refs::options()).unwrap();
        let io = Arc::new(Mutex::new(StoreIo::new(dir.path(), Arc::new(cs))));
        let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io, None));
        (dir, manual, fs)
    }

    #[test]
    fn a_spawned_flusher_ends_when_the_fs_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let fs = arc_fs(dir.path());
        let h = spawn_flusher(Arc::downgrade(&fs));
        assert!(wait_until(WAIT, || fs.test_flusher_running()), "the flusher runs");
        drop(fs);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(h.join().is_ok());
        });
        let ok = rx.recv_timeout(WAIT).expect("the flusher thread ends within 5 s after the drop");
        assert!(ok, "the flusher thread ended with no panic");
    }
}
