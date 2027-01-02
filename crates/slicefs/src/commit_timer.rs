//! Periodic commit of the metadata store while mounted (#18).
//!
//! Metadata reaches disk only at `commit()`. Without this timer, commit runs
//! only at unmount, so a crash loses every change since mount. The timer
//! commits every `interval` when something changed, so a crash loses at most
//! about one interval of changes. Files still open at the crash keep the
//! content they had at their last release.
//!
//! A commit holds the filesystem's commit gate exclusively for its cut only.
//! Every FUSE callback holds it shared, so the cut never sees half of an
//! operation (for example an inode created but not yet linked). The cut
//! switches the generation (#108): it takes the metadata state and cuts the
//! write log, and requests after it go to the next generation. The slow part
//! (the metadata nodes, O(files), about 1.3 s at 78k files; the syncs; the
//! root record) runs after the gate is released, so FUSE requests wait only
//! for the cut.
//!
//! Each commit here also holds the head lock of the file system
//! (`SliceFsFilesystem::hold_head`) from before the gate to its end. The
//! request thread of the mount holds that lock from the read of a target of
//! the mounted ref to the write of a ref at that target, so no commit of the
//! timer moves the head between the two (review WR-02 of Phase 35).
//!
//! On a busy store (Phase 71, REL-03): a commit gives `MetaError::Busy` when
//! its pre-gate sync or a later store wait ends busy. The timer has no retry
//! (its interval is its retry). `root commit` on a mount runs on the
//! blocking busy retry ([`commit_retrying`], D-14): a busy try is followed by
//! a new whole commit after a pause with no gate held, while the store makes
//! progress. Its cut hands back at once when the upload slots are full
//! (D-15), so requests do not wait behind a slot wait of the cut. After a
//! busy cut, the retry keeps the next free upload slot for its next cut
//! (`storage_engine::SlotReservation`, plan 71-16): writers that fill the
//! slots again cannot keep the cut busy while the store makes progress.

use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use chunk_store::sync::raw::RwLock;
use chunk_store::sync::MutexGuard;

use crate::filesystem::{Pause, SliceFsFilesystem};
use crate::handlers::{retry_busy_with, GiveUp, Retried, RetryOpts};
use crate::stop::StopSignal;
use metadata::store::CommitOutcome;
use slicefs_traits::metadata::MetaError;

use crate::util::ts;

/// Default `--commit-interval` in seconds.
pub const DEFAULT_COMMIT_INTERVAL_SECS: u64 = 30;

/// How long a timed commit took.
#[derive(Debug, Clone, Copy)]
pub struct CommitTimes {
    /// Wait for the exclusive commit gate.
    pub gate_wait: Duration,
    /// Time the gate was held exclusively (FUSE requests wait this long).
    pub hold: Duration,
    /// Whole commit, from the gate request to the durable root.
    pub total: Duration,
}

/// One timed commit (the commit of the timer): a clean cut of the open
/// files (#20) under the exclusive gate, then the rest of the commit, with
/// the head lock held. It does no commit and returns `Ok(None)` when the
/// file system is shut down (`SliceFsFilesystem::shutdown`): the final
/// commit of the shutdown holds the writes. The check runs again with the
/// exclusive gate held: a commit that waited for the gate while the destroy
/// work held it shared gets the gate only after that work, when the write
/// log is shut down and the chunk store is closed. A commit that is queued
/// for the gate first does not always get it first: when the last shared
/// hold ends, the std `RwLock` wakes the writer, and a new shared request
/// can take the gate before the woken writer runs (issue #332).
pub fn timed_commit(fs: &SliceFsFilesystem, gate: &RwLock<()>) -> Result<Option<CommitTimes>, MetaError> {
    let head = fs.hold_head();
    Ok(commit(fs, gate, None, &head, None, None)?.map(|(t, _)| t))
}

/// The commit of `root commit` on a mounted store (ROOT-06): the commit of
/// the timer and the unmount, with `message` in the commit object, and the
/// outcome of the commit. As [`timed_commit`], `Ok(None)` and no
/// commit when the file system is shut down (checked before and after the
/// gate), so no commit comes after the final commit of the unmount. It
/// returns after the objects are durable and the commit of the branch has
/// moved its head (`ChunkStore::commit_branch`).
/// The caller holds the head lock `head` (`SliceFsFilesystem::hold_head`),
/// and can keep it after the commit, up to the tag of `--snapshot`.
pub fn commit_now(
    fs: &SliceFsFilesystem,
    gate: &RwLock<()>,
    message: Option<String>,
    head: &MutexGuard<'_, ()>,
) -> Result<Option<CommitOutcome>, MetaError> {
    Ok(commit(fs, gate, message, head, None, None)?.map(|(_, o)| o))
}

/// [`commit_now`] on the blocking busy retry (D-14, REL-03): `root commit`
/// on a mount. Each try is one whole commit: the pre-gate sync, the cut
/// under the exclusive gate, and the finish. A try that ends with
/// `MetaError::Busy` (also after a made cut: the dropped `PreparedCommit`
/// gives its trees back to the next commit) is followed by a new whole
/// commit, after a pause on the clock of the mount with no gate held. The
/// retry goes on while the store makes progress
/// ([`crate::handlers::retry_busy_with`]); `opts` gives its options, and
/// busy is always the type of the result (`busy_by_result`), not the busy
/// mark of the thread. `hand_back` is the hand-back of the cut of each try
/// (D-15). The retry has one slot reservation
/// (`storage_engine::SlotReservation`, plan 71-16, review WR-01): a cut that
/// hands back registers it, so the next upload slot that frees stays free
/// for the next try, and writers that fill the slots again before each cut
/// cannot keep the commit busy while the store makes progress. A made cut
/// releases it, and the drop at the return ends it on every path (success,
/// give-up, stop, error). A give-up gives the error of [`retried_result`].
/// The caller holds the head lock `head`; `opts.allow_ranks` must allow it in
/// a pause.
pub fn commit_retrying(
    fs: &SliceFsFilesystem,
    gate: &RwLock<()>,
    message: Option<String>,
    head: &MutexGuard<'_, ()>,
    hand_back: Option<Duration>,
    opts: RetryOpts,
) -> Result<Option<CommitOutcome>, MetaError> {
    let reserve = storage_engine::SlotReservation::new();
    retried_unit(fs, "commit", opts, || commit(fs, gate, message.clone(), head, hand_back, Some(&reserve)).map(|o| o.map(|(_, o)| o)))
}

/// One commit unit on the blocking busy retry (D-14): `unit` makes one try,
/// a whole commit. The commit after replay (`mount::recover_pending`) has
/// no gate and no cut of a file system (the recovery file system has no
/// requests), so its unit is the metadata commit alone; [`commit_retrying`]
/// gives a whole commit of the mount. A failed try drops its prepared
/// commit, so the next try is a new whole commit. Busy is the type of the
/// result, `MetaError::Busy` (`busy_by_result`; the other options are
/// `opts`). A give-up gives the error of [`retried_result`].
pub(crate) fn retried_unit<T>(fs: &SliceFsFilesystem, what: &str, opts: RetryOpts, unit: impl FnMut() -> Result<T, MetaError>) -> Result<T, MetaError> {
    let opts = RetryOpts { busy_by_result: true, ..opts };
    retried_result(fs, what, retry_busy_with(fs, what, opts, unit, is_busy))
}

/// True for a result that is the typed busy error (`MetaError::Busy`).
pub(crate) fn is_busy<T>(r: &Result<T, MetaError>) -> bool {
    matches!(r, Err(MetaError::Busy { .. }))
}

/// The result of a retried commit unit (`what`, for the text). `Done` gives
/// its result. A give-up at the stall gives `MetaError::Busy` with the stall
/// limit of the retry (D-18: the text names the limit, also when the last
/// try ended at a hand-back, which has no limit) and the store error of the
/// last try as its source. A stop or a shut down is not busy (owner answer
/// Q2): an I/O error of kind `Interrupted` whose text says why. A deadline
/// does not come (a commit runs in no request scope); it would be a busy
/// give-up too.
pub(crate) fn retried_result<T>(fs: &SliceFsFilesystem, what: &str, r: Retried<Result<T, MetaError>>) -> Result<T, MetaError> {
    let (last, why) = match r {
        Retried::Done(r) => return r,
        Retried::GaveUp { last, why, .. } => (last, why),
    };
    let stopped = |why: &str| stopped_error(what, why);
    match why {
        GiveUp::Stalled | GiveUp::Deadline => Err(MetaError::busy(Some(fs.stall_limit()), busy_source(last))),
        GiveUp::Stopped => Err(stopped(STOP_WHY)),
        GiveUp::ShutDown => Err(stopped("the file system shut down while the store was busy")),
    }
}

/// The reason of the stop error of a commit that a stop signal ended while
/// the store was busy: at the stop of its busy retry ([`retried_result`]), or
/// in an upload wait of the stop rule ([`commit`], Phase 73.1).
pub(crate) const STOP_WHY: &str = "a stop signal came while the store was busy";

/// The stop error of the commit unit `what` (owner answer Q2 of Phase 71: a
/// stop is not busy): an I/O error of kind `Interrupted` whose text says
/// that the unit was not made, and `why`.
fn stopped_error(what: &str, why: &str) -> MetaError {
    MetaError::Io(std::io::Error::new(std::io::ErrorKind::Interrupted, format!("the {what} was not made: {why}")))
}

/// True when an error of a store call of this thread can be the end of an
/// upload wait at the stop (Phase 73.1): the stop flag of the store is set and
/// the thread runs in the stop rule (`storage_engine::StopEnds`: the timer
/// thread, `root commit`). A thread out of the scope (the final commit) never
/// gets such an end, so its errors keep their type. The recovery of a
/// joined root (`mount::recover_pending` in `start_in`) also runs in the
/// scope.
pub(crate) fn ended_by_stop(fs: &SliceFsFilesystem) -> bool {
    fs.stop_flag().is_set() && storage_engine::StopEnds::current()
}

/// True when the error `e` (not busy: no `MetaError::Busy` in its chain) of
/// a store call of this thread can be the end of an upload wait at the stop
/// ([`ended_by_stop`]). The replay of a joined root (`mount::recover_pending`,
/// plan 73.1-09) then names the stop ([`STOP_WHY`]) in place of the error of
/// the stopped call. A busy give-up keeps its text and its busy type.
pub(crate) fn stopped_not_busy(fs: &SliceFsFilesystem, e: &(dyn std::error::Error + 'static)) -> bool {
    !crate::is_busy_error(e) && ended_by_stop(fs)
}

/// `e`, or the stop error of a commit when a stop ended an upload wait of the
/// commit ([`ended_by_stop`]). The engine gives a stopped wait as a plain
/// I/O error, which the cut and the finish give as `MetaError::Corrupted`;
/// the stop error says what happened. A busy error keeps its type. A real
/// error at the same moment is reported as the stop: the edits stay, and the
/// final commit meets that error again and reports it.
fn stop_or(fs: &SliceFsFilesystem, e: MetaError) -> MetaError {
    stop_or_unit(fs, "commit", e)
}

/// [`stop_or`] for the commit unit `what` (the text of the stop error): the
/// commit after the replay of a joined root (`mount::recover_pending`, plan
/// 73.1-09) gives "the commit after replay was not made: ...", as its retry
/// does at a stop ([`retried_result`]).
pub(crate) fn stop_or_unit(fs: &SliceFsFilesystem, what: &str, e: MetaError) -> MetaError {
    if !matches!(e, MetaError::Busy { .. }) && ended_by_stop(fs) { stopped_error(what, STOP_WHY) } else { e }
}

/// The store error of a busy result, if it has one.
fn busy_source<T>(last: Result<T, MetaError>) -> Option<std::io::Error> {
    match last {
        Err(MetaError::Busy { source, .. }) => source,
        _ => None,
    }
}

/// `timed_commit` with `message`: `Ok(None)` and no commit when the file
/// system is shut down, checked before the sync and with the exclusive gate
/// held (see `timed_commit`). Every commit of this module comes here, so no
/// commit runs after the final commit. `_head` is the head lock, which the
/// caller holds. `hand_back` is the hand-back scope of the cut (D-15; `None`:
/// no scope, the cut waits for a slot by the stall rule, Phase 70).
/// `reserve` is the slot reservation of a retry ([`commit_retrying`]): the
/// pre-gate sync and the cut run in its owner scope (the pause hook between
/// them does not), and a made cut releases it.
///
/// A thread in the stop rule (`storage_engine::StopEnds`: the timer thread and
/// `root commit`, Phase 73.1) ends an upload wait at the stop signal of the
/// store. Then the commit gives the stop error of a commit ("the commit was
/// not made: a stop signal came while the store was busy", `Interrupted`),
/// not `Corrupted`: a stopped pre-gate sync returns it before the exclusive
/// gate, and a stopped cut or finish gives it in place of its own error. The
/// edits stay for the final commit (a failed finish drops its
/// `PreparedCommit`, which gives the edits back).
fn commit(
    fs: &SliceFsFilesystem,
    gate: &RwLock<()>,
    message: Option<String>,
    _head: &MutexGuard<'_, ()>,
    hand_back: Option<Duration>,
    reserve: Option<&storage_engine::SlotReservation>,
) -> Result<Option<(CommitTimes, CommitOutcome)>, MetaError> {
    if fs.is_shut_down() {
        return Ok(None);
    }
    // A busy mark of an earlier call must not make an error of this commit
    // busy (research P6).
    chunk_store::clear_store_busy();
    // Sync the objects so far before the gate: writes go on while
    // it runs, and the sync inside the commit (pre_root_sync) then
    // has only the bytes written since (#108). A busy sync (no upload of
    // the store ended for the stall limit) ends the commit here, before
    // the gate, with `MetaError::Busy` (research P4): with the slots full,
    // the cut would meet the same busy store under the gate. Another error
    // is seen again by that sync, which fails the commit. The owner of a
    // reservation may use its kept slot here: with one slot, a sync that
    // could not would wait for its own reservation.
    let synced = {
        let _own = reserve.map(storage_engine::SlotReservation::enter);
        fs.content().sync()
    };
    match synced {
        Err(e) if chunk_store::is_store_busy(&e) => {
            return Err(metadata::store_io::busy_or(e, |e| MetaError::Io(std::io::Error::other(e))));
        }
        // The stop ended the sync (Phase 73.1): the cut would meet the stop
        // under the exclusive gate, so the commit ends here.
        Err(_) if ended_by_stop(fs) => return Err(stopped_error("commit", STOP_WHY)),
        _ => {}
    }
    fs.pause(Pause::CommitGateWait);
    // The times of the log line are on the clock of the mount.
    let clock = fs.clock();
    let w = clock.now();
    // The gate of `fs` through `gate_exclusive`: its rank entry for the span
    // of the hold (D-16), the count of exclusive waiters while it waits (a
    // test hook sees the queued commit), and at the end of the hold (also at
    // the return below) the wake of the requests that wait for the gate
    // (#839).
    debug_assert!(std::ptr::eq(gate, &*fs.commit_gate()), "a commit takes the commit gate of its own file system");
    let all = fs.gate_exclusive();
    if fs.is_shut_down() {
        return Ok(None);
    }
    let gate_wait = clock.now().saturating_sub(w);
    let t = clock.now();
    // Only the generation switch runs under the gate (#108). With a
    // hand-back (D-15, a commit that retries), a put of the cut that finds
    // the upload slots full ends busy after the hand-back, so the retry
    // waits outside the gate. Only the cut is in the scope: the finish
    // after the gate waits by the stall rule. A cut that hands back
    // registers the reservation of a retry (plan 71-16); a made cut releases
    // it, so the finish keeps no slot from the writers.
    let cut = {
        let _hand_back = hand_back.map(|d| storage_engine::HandBack::enter(Some(d)));
        let _own = reserve.map(storage_engine::SlotReservation::enter);
        fs.commit_cut_begin_with(message)
    };
    drop(all);
    let hold = clock.now().saturating_sub(t);
    fs.note_gate_hold(hold);
    let cut = cut.map_err(|e| stop_or(fs, e))?;
    if let Some(r) = reserve {
        r.release();
    }
    fs.pause(Pause::CommitGateReleased);
    let outcome = fs.commit_cut_finish_outcome(cut).map_err(|e| stop_or(fs, e))?;
    Ok(Some((CommitTimes { gate_wait, hold, total: clock.now().saturating_sub(w) }, outcome)))
}

/// Start the timer thread. It stops at once when `shutdown` is stopped, the store is
/// dropped, or a commit finds the file system shut down.
///
/// The thread runs in the stop rule (`storage_engine::StopEnds`, Phase 73.1
/// rule 1): after a stop signal of the store, an upload wait of a commit (the
/// pre-gate sync, or the cut under the exclusive gate) ends at its next turn.
/// The commit then fails with the stop error and frees the gate, and its edits
/// stay for the final commit. So the final commit does not wait behind a timer
/// commit for up to the stall limit. This thread never runs the final commit,
/// so the scope stays for its whole life.
pub fn spawn_commit_timer(
    fs: Weak<SliceFsFilesystem>,
    gate: Arc<RwLock<()>>,
    interval: Duration,
    shutdown: Arc<StopSignal>,
) -> JoinHandle<()> {
    // The thread takes its track before this returns: a clock that a test
    // moves waits for each pass of this loop, also the first (#489).
    shutdown
        .spawn_loop("slicefs-commit", move |shutdown| {
            let _stop_ends = storage_engine::StopEnds::enter();
            loop {
                // A stop wakes the wait at once.
                if shutdown.wait(interval) {
                    return;
                }
                let Some(fs) = fs.upgrade() else { return };
                if shutdown.is_stopped() {
                    return;
                }
                if !fs.meta().has_uncommitted_changes() {
                    continue;
                }
                match timed_commit(&fs, &gate) {
                    // The file system is shut down: no commit is left to do.
                    Ok(None) => return,
                    Ok(Some(t)) => eprintln!("[{}][t={}][commit-timer] committed: gate_wait_ms={} hold_ms={} total_ms={} relog_bytes={}",
                        ts(), crate::util::epoch(), t.gate_wait.as_millis(), t.hold.as_millis(), t.total.as_millis(),
                        fs.test_last_relog_bytes()),
                    Err(e) => eprintln!("[{}][commit-timer] commit failed: {}", ts(), e),
                }
            }
        })
        .expect("spawn commit timer thread")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filesystem::SliceFsFilesystem;
    use metadata::store::DictMetadataStore;
    use slicefs_traits::metadata::MetadataStore;
    use metadata::store_io::StoreIo;
    use std::sync::{mpsc, Mutex};
    use storage_engine::ManualClock;

    /// What the test sees of the timer pass while it holds the gate.
    enum Seen {
        /// The pass of the timer is at the gate (the pause hook
        /// `CommitGateWait`): it waits there while the test holds the gate.
        AtGate,
        /// The `advance` of the test returned or panicked (its settle cap):
        /// with no `AtGate` before it, the timer never tried a commit.
        AdvanceEnded,
    }

    /// Sends `AdvanceEnded` when it is dropped: also when `advance` panics,
    /// so the test does not wait for an event that never comes (#724).
    struct AdvanceEnd(mpsc::Sender<Seen>);

    impl Drop for AdvanceEnd {
        fn drop(&mut self) {
            let _ = self.0.send(Seen::AdvanceEnded);
        }
    }

    // The timer commits a change, and it waits for an operation in progress.
    // The gate is held before the timer starts, so the timer cannot commit
    // before the operation, and the test sees the timer queued for the
    // exclusive gate (no fixed sleep). Issue #332: the timer started first,
    // and a test thread that did not run for one interval (200 ms) before
    // its gate hold let the timer commit the create first. The timer waits
    // on a manual clock: its interval passes only by `advance`.
    #[test]
    fn timer_commits_changes_and_waits_for_the_gate() {
        let interval = Duration::from_millis(200);
        let dir = tempfile::tempdir().unwrap();
        let io = Arc::new(Mutex::new(StoreIo::open(dir.path()).unwrap()));
        let fs = Arc::new(SliceFsFilesystem::new(DictMetadataStore::new(io.clone()), io.clone(), None));
        let manual = ManualClock::new();
        let stop = crate::stop::StopSignal::with_clock(manual.clone());

        let (ino, fh) = fs.test_create(1, "f", 0o100_644, 0o022, 0, 0).unwrap();
        // An operation in progress holds the gate: no commit may happen meanwhile.
        let h = {
            let gate = fs.commit_gate();
            let op = gate.read().unwrap();
            let h = spawn_commit_timer(Arc::downgrade(&fs), fs.commit_gate(), interval, stop.clone());
            fs.test_write(fh, 0, b"timer").unwrap();
            fs.test_release(ino, fh).unwrap();
            // An advance of zero waits until the timer is in its first wait
            // on the clock (#724: no real-time limit for that).
            manual.advance(Duration::ZERO);
            assert_eq!(manual.next_deadline(), Some(interval), "the timer waits on the clock");
            let (seen_tx, seen) = mpsc::channel();
            let at_gate = Mutex::new(seen_tx.clone());
            fs.test_set_pause_hook(Some(Arc::new(move |at| {
                if matches!(at, Pause::CommitGateWait) {
                    let _ = at_gate.lock().unwrap().send(Seen::AtGate);
                }
            })));
            std::thread::scope(|sc| {
                // The pass of the timer waits for the gate, and the advance
                // waits for the pass: it returns after the commit.
                let clock = &manual;
                let adv = sc.spawn(move || {
                    let _end = AdvanceEnd(seen_tx);
                    clock.advance(interval);
                });
                // The test waits for the event, not for a time: the pass is
                // at the gate, or the advance ended without it (a failure).
                match seen.recv() {
                    Ok(Seen::AtGate) => {}
                    Ok(Seen::AdvanceEnded) | Err(_) => panic!("the advance ended, and the timer did not try a commit: {:?}", adv.join().err()),
                }
                // The hook runs just before the gate request: wait until the
                // timer is queued for the exclusive gate. The state or the end
                // of the advance ends this loop, not a time.
                while fs.test_gate_exclusive_waiters() != 1 {
                    if let Ok(Seen::AdvanceEnded) = seen.try_recv() {
                        panic!("the advance ended, and the timer did not wait for the gate: {:?}", adv.join().err());
                    }
                    std::thread::yield_now();
                }
                assert!(fs.meta().current_root().is_none(), "commit must wait for the operation");
                drop(op);
                adv.join().unwrap();
            });
            fs.test_set_pause_hook(None);
            h
        };
        assert!(!fs.meta().has_uncommitted_changes(), "the pass of the timer committed");
        let root = fs.meta().current_root().unwrap();

        // The committed root has the file, as a reload after a crash would see it.
        let reloaded = DictMetadataStore::load_from_root(io.clone(), &root).unwrap();
        let fs2 = SliceFsFilesystem::new(reloaded, io, None);
        assert_eq!(fs2.meta().lookup(1, "f").unwrap(), ino);
        assert_eq!(fs2.test_read(ino, 0, 16).unwrap(), b"timer");

        // No change: no new commit in three more passes.
        manual.advance(interval * 3);
        assert_eq!(fs.meta().current_root(), Some(root));
        stop.stop();
        h.join().unwrap();
    }

    /// A file system on a disk store with a buffered write log, as a mount has.
    fn fs_on_disk(dir: &std::path::Path) -> Arc<SliceFsFilesystem> {
        use metadata::wal::{create_wal, WalConfig};
        let (io, log) = StoreIo::open_on_branch(dir).unwrap();
        let io = Arc::new(Mutex::new(io));
        let mut meta = DictMetadataStore::new(io.clone());
        meta.set_wal(create_wal(WalConfig::FlushOnFsync, log).unwrap());
        let fs = Arc::new(SliceFsFilesystem::new(meta, io, Some(dir.to_path_buf())));
        fs.meta().commit().unwrap();
        fs
    }

    // IN-01 of the Phase 20 review: a commit of the timer that gets the gate
    // after `shutdown()` (it waited for the gate while the destroy work ran)
    // does no commit. The destroy work committed, then shut down the write
    // log and sealed the active pack. Before the fix the timer called a
    // commit with no shutdown check, which made a full commit here. Since
    // #332 every commit has the check (`timed_commit`).
    #[test]
    fn no_timed_commit_after_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        let (ino, fh) = fs.test_create(1, "f", 0o100_644, 0o022, 0, 0).unwrap();
        fs.test_write(fh, 0, b"down").unwrap();
        fs.test_release(ino, fh).unwrap();
        assert!(fs.shutdown(), "the destroy commit succeeded");
        let root = fs.meta().current_root();
        let r = timed_commit(&fs, &fs.commit_gate());
        assert!(matches!(r, Ok(None)), "no timed commit after shutdown: {:?}", r.map(|t| t.map(|t| t.total)));
        assert_eq!(fs.meta().current_root(), root, "the root of the destroy work stays");
    }

    // F2, T-35-17: the commit of a `root commit` request that meets a
    // shut-down file system does no commit: no commit after the final one.
    #[test]
    fn commit_now_after_shutdown_gives_none() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        assert!(fs.shutdown(), "the destroy commit succeeded");
        let (root, head) = (fs.meta().current_root(), fs.meta().head_commit());
        fs.test_create(1, "late", 0o100_644, 0o022, 0, 0).unwrap();
        let r = commit_now(&fs, &fs.commit_gate(), Some("m".to_string()), &fs.hold_head());
        assert!(matches!(r, Ok(None)), "no commit after shutdown: {:?}", r.map(|o| o.map(|o| o.commit)));
        assert_eq!((fs.meta().current_root(), fs.meta().head_commit()), (root, head), "the head does not move");
    }

    // IN-01: the timer loop after `shutdown()`. A change after the destroy
    // work makes the timer try a commit; it makes none, and the timer ends.
    #[test]
    fn the_timer_does_not_commit_after_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        assert!(fs.shutdown(), "the destroy commit succeeded");
        let root = fs.meta().current_root();
        fs.test_create(1, "late", 0o100_644, 0o022, 0, 0).unwrap();
        assert!(fs.meta().has_uncommitted_changes(), "a change after the destroy work");
        let interval = Duration::from_millis(50);
        let manual = ManualClock::new();
        let stop = crate::stop::StopSignal::with_clock(manual.clone());
        let h = spawn_commit_timer(Arc::downgrade(&fs), fs.commit_gate(), interval, stop.clone());
        // An advance of zero waits until the timer is in its first wait.
        manual.advance(Duration::ZERO);
        assert_eq!(manual.next_deadline(), Some(interval), "the timer waits on the clock");
        // The advance waits for the pass. When the pass ends the loop, its
        // track ends: no wait of the timer is left on the clock.
        manual.advance(interval);
        let ended = manual.next_deadline().is_none();
        stop.stop();
        h.join().unwrap();
        assert!(ended, "the timer ended when it found the file system shut down");
        assert!(fs.meta().has_uncommitted_changes(), "the timer made no commit");
        assert_eq!(fs.meta().current_root(), root, "the root of the destroy work stays");
    }

    // #108 / S5: a timed commit holds the gate exclusively only for its cut
    // (the generation switch). It writes the metadata nodes and syncs with
    // the gate released, so a write that comes then does not wait for the
    // commit. The pause hook stops the commit where it released the gate;
    // the test checks the state there and counts the puts, with no clock.
    // The cut takes the dirty entries of the maps (the hot path flushes a
    // map at `TREE_FLUSH` dirty entries, but not while a commit is prepared
    // or another flush runs), and the node writes are of the same entries,
    // so the ratio of the two times is the CPU speed over the sync speed of
    // the host. A test of that ratio failed on busy runners
    // (issue #332).
    #[test]
    fn a_timed_commit_writes_its_nodes_with_the_gate_released() {
        const FILES: usize = 2_000;
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        let gate = fs.commit_gate();
        for i in 0..FILES {
            let (ino, fh) = fs.test_create(1, &format!("f{i}"), 0o100_644, 0o022, 0, 0).unwrap();
            fs.test_write(fh, 0, &(i as u64).to_le_bytes()).unwrap();
            fs.test_release(ino, fh).unwrap();
        }
        let (ino, fh) = fs.test_create(1, "busy", 0o100_644, 0o022, 0, 0).unwrap();
        let before = fs.meta().current_root();

        /// What the hook sees where the commit released the gate.
        struct Released {
            puts: u64,
            gate_free: bool,
            root_moved: bool,
            wrote: bool,
        }
        let at_wait = Arc::new(Mutex::new(None::<u64>));
        let at_release = Arc::new(Mutex::new(None::<Released>));
        {
            let (weak, gate) = (Arc::downgrade(&fs), Arc::clone(&gate));
            let (at_wait, at_release) = (Arc::clone(&at_wait), Arc::clone(&at_release));
            fs.test_set_pause_hook(Some(Arc::new(move |at| {
                let Some(fs) = weak.upgrade() else { return };
                match at {
                    Pause::CommitGateWait => *at_wait.lock().unwrap() = Some(fs.content().put_counts().puts),
                    Pause::CommitGateReleased => {
                        let puts = fs.content().put_counts().puts;
                        let gate_free = gate.try_write().is_ok();
                        let root_moved = fs.meta().current_root() != before;
                        // A write as a FUSE callback makes it: on another
                        // thread, with the gate shared. It ends at once when
                        // the gate is free.
                        let (tx, rx) = std::sync::mpsc::channel();
                        let w = Arc::clone(&fs);
                        std::thread::spawn(move || {
                            let _op = w.gate_shared();
                            let _ = tx.send(w.test_write(fh, 0, b"during").is_ok());
                        });
                        // real time: watchdog: the bound of the wait for the write; a write that did not end in it counts as false, and the test fails on it
                        let wrote = rx.recv_timeout(Duration::from_secs(10)).unwrap_or(false);
                        *at_release.lock().unwrap() = Some(Released { puts, gate_free, root_moved, wrote });
                    }
                    _ => {}
                }
            })));
        }
        let t = timed_commit(&fs, &gate).unwrap().expect("the file system is not shut down");
        let end_puts = fs.content().put_counts().puts;
        fs.test_set_pause_hook(None);
        let wait_puts = at_wait.lock().unwrap().take().expect("the hook ran before the gate wait");
        let r = at_release.lock().unwrap().take().expect("the hook ran where the gate was released");
        let nodes = fs.meta().last_commit_stats().nodes_written;
        eprintln!("commit of {FILES} files: puts in the cut {}, after the cut {}, nodes {nodes}, hold {:?}, total {:?}",
            r.puts - wait_puts, end_puts - r.puts, t.hold, t.total);
        assert!(r.gate_free, "the gate is free when the commit writes its nodes");
        assert!(!r.root_moved, "the root moves only after the gate is released");
        assert!(r.wrote, "a write ended while the commit was stopped after its cut");
        assert_eq!(r.puts, wait_puts, "the cut put no object with the gate held");
        assert!(nodes > 1 && end_puts - r.puts >= nodes,
            "the {nodes} nodes of the commit were put after the gate was released ({} puts)", end_puts - r.puts);
        assert_ne!(fs.meta().current_root(), before, "the commit moved the root");
        fs.test_release(ino, fh).unwrap();
        assert_eq!(fs.test_read(ino, 0, 16).unwrap(), b"during", "the write during the commit is kept");
    }

    /// D-18 and owner answer Q2: the result of a retried commit unit. `Done`
    /// passes. A give-up at the stall is `MetaError::Busy` that names the
    /// stall limit of the retry, also when the last try ended at a hand-back
    /// (a busy error with no limit), and keeps the store error of the last
    /// try. A stop and a shut down are not busy: `Interrupted`, with a text
    /// that says why.
    // Phase 73.1: `stop_or` gives the stop error only for a non-busy error of
    // a thread in the stop rule (`StopEnds`) when the stop flag is set. A
    // busy error keeps its type; with no stop, or out of the scope (the final
    // commit), the error passes as it is.
    #[test]
    fn stop_or_maps_only_a_non_busy_error_in_the_stop_rule_after_a_stop() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        let other = || MetaError::Corrupted("commit: object sync failed: the call was stopped".into());
        let is_stop = |e: &MetaError| matches!(e, MetaError::Io(io) if io.kind() == std::io::ErrorKind::Interrupted && io.to_string().contains(STOP_WHY));
        {
            let _scope = storage_engine::StopEnds::enter();
            assert!(matches!(stop_or(&fs, other()), MetaError::Corrupted(_)), "no stop: the error passes");
        }
        fs.stop_flag().stop_process();
        assert!(matches!(stop_or(&fs, other()), MetaError::Corrupted(_)), "out of the scope (the final commit): the error passes");
        let _scope = storage_engine::StopEnds::enter();
        assert!(matches!(stop_or(&fs, MetaError::busy_unknown()), MetaError::Busy { .. }), "a busy error keeps its type");
        let e = stop_or(&fs, other());
        assert!(is_stop(&e), "in the scope after a stop: the stop error, not {e:?}");
    }

    // Plan 73.1-09: the replay of a joined root names the stop only for a
    // non-busy error of a thread in the stop rule after a stop; a busy error
    // (also in the chain of another error) keeps its text.
    #[test]
    fn stopped_not_busy_needs_the_stop_the_scope_and_no_busy_error() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        let plain = std::io::Error::other("errno 5");
        let busy = std::io::Error::other(MetaError::busy(Some(Duration::from_secs(7)), None));
        {
            let _scope = storage_engine::StopEnds::enter();
            assert!(!stopped_not_busy(&fs, &plain), "no stop");
        }
        fs.stop_flag().stop_process();
        assert!(!stopped_not_busy(&fs, &plain), "out of the scope");
        let _scope = storage_engine::StopEnds::enter();
        assert!(stopped_not_busy(&fs, &plain), "in the scope after a stop");
        assert!(!stopped_not_busy(&fs, &busy), "a busy error in the chain keeps its text");
    }

    #[test]
    fn a_retried_commit_gives_busy_with_the_stall_limit_and_a_stop_is_not_busy() {
        let dir = tempfile::tempdir().unwrap();
        let fs = fs_on_disk(dir.path());
        let limit = Duration::from_secs(7);
        fs.test_set_stall_limit(limit);
        let busy = || Err::<u32, _>(MetaError::busy(None, Some(std::io::Error::other("the hand-back of the cut"))));
        let gave_up = |why| Retried::GaveUp { last: busy(), why, waited: limit };
        assert!(matches!(retried_result(&fs, "commit", Retried::Done(Ok(7))), Ok(7)), "Done passes");
        for why in [GiveUp::Stalled, GiveUp::Deadline] {
            match retried_result(&fs, "commit", gave_up(why)) {
                Err(MetaError::Busy { stall, source, .. }) => {
                    assert_eq!(stall, Some(limit), "{why:?}: the busy error names the stall limit of the retry");
                    assert_eq!(source.map(|e| e.to_string()), Some("the hand-back of the cut".to_string()), "{why:?}: the store error of the last try");
                }
                other => panic!("{why:?}: not MetaError::Busy: {other:?}"),
            }
        }
        for (why, text) in [(GiveUp::Stopped, "a stop signal"), (GiveUp::ShutDown, "shut down")] {
            match retried_result(&fs, "commit", gave_up(why)) {
                Err(MetaError::Io(e)) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::Interrupted, "{why:?}");
                    assert!(e.to_string().contains(text) && e.to_string().contains("the commit was not made"), "{why:?}: {e}");
                }
                other => panic!("{why:?}: a stop is not busy: {other:?}"),
            }
        }
    }
}
