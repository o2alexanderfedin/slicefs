//! The lease of the branch of a writable mount: how it is kept, and what the
//! user reads when it is busy, waited for, forced or lost.
//!
//! - [`RenewThread`] renews the lease every `Tuning::renew_every` (half of
//!   `Tuning::renew`), from a thread that
//!   holds no SliceFS lock. When another writer has taken the branch, the front
//!   is failed (`ChunkStore::is_failed`): every later write and commit is an
//!   error (EIO), reads of committed data go on. The thread prints one line
//!   that names the branch.
//! - [`LeaseSetup::open_options`] gives the open of the branch its progress
//!   printer (one line at most every [`PRINT_EVERY`]) and the line of
//!   `--force-takeover`.
//! - The texts are functions, so a test reads the same words as a user.
//!
//! The times of the lease are the ones of the engine `Tuning` of the store:
//! the `Tuning` of the `App` (`crate::AppBuilder::tuning`). A test gives an
//! `App` with shorter ones; a mount takes the defaults.

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use chunk_store::ChunkStore;
use storage_engine::{HostIds, OpenOptions, Tuning, Verdict, WaitInfo, WriterId};

use crate::stop::StopSignal;

/// The most often that a wait prints a line.
pub const PRINT_EVERY: Duration = Duration::from_secs(10);

/// Where the lines of the lease go. A mount: `stderr`. A test: a list.
pub type Sink = Arc<dyn Fn(&str) + Send + Sync>;

/// The sink of a mount.
pub fn stderr_sink() -> Sink {
    Arc::new(|line| eprintln!("{line}"))
}

/// How the lease of one open is told. `Default` is what a mount uses: one
/// line per [`PRINT_EVERY`], on `stderr`. The times of the lease are the
/// `Tuning` of the store, not a field here.
#[derive(Clone)]
pub struct LeaseSetup {
    /// The most often that a wait prints a line.
    pub print_every: Duration,
    /// Where the lines go.
    pub sink: Sink,
}

impl Default for LeaseSetup {
    fn default() -> Self {
        LeaseSetup { print_every: PRINT_EVERY, sink: stderr_sink() }
    }
}

impl std::fmt::Debug for LeaseSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseSetup").field("print_every", &self.print_every).finish_non_exhaustive()
    }
}

impl LeaseSetup {
    /// The printer of a wait: one line at most every `print_every` of the
    /// time that the open waited (`WaitInfo::waited`, on the clock of the
    /// engine), not of real time. A new open starts with no line printed.
    /// One open can watch again from zero (a swap that lost a race, the watch
    /// of `expire` after the watch of a restart): the time counts on over the
    /// new watch.
    pub fn on_wait(&self) -> storage_engine::OnWait {
        let (sink, every) = (self.sink.clone(), self.print_every);
        let waited = Mutex::new(Waited::default());
        Arc::new(move |info: WaitInfo| {
            let mut guard = waited.lock().unwrap_or_else(PoisonError::into_inner);
            let w = &mut *guard;
            if info.waited < w.watch {
                // A new watch: the old one counts in the whole wait.
                w.before += w.watch;
            }
            w.watch = info.waited;
            let total = w.before + info.waited;
            if w.printed.is_none_or(|at| total.saturating_sub(at) >= every) {
                w.printed = Some(total);
                sink(&wait_text(&info));
            }
        })
    }

    /// The options of the open of a branch of a store with the tuning `t`:
    /// the printer of a wait and, with `force`, the takeover at once and the
    /// line that says it. The line of a restart names `t.renew + t.poll`.
    pub fn open_options(&self, force: bool, t: &Tuning) -> OpenOptions {
        let on_wait = self.on_wait();
        // The engine tells the holder again when its swap lost a race (the old
        // writer renewed at that moment): one line for each holder.
        let sink = self.sink.clone();
        let told: Mutex<Option<WriterId>> = Mutex::new(None);
        let on_force: storage_engine::OnForce = Arc::new(move |branch, holder| {
            let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
            if *told != Some(holder) {
                *told = Some(holder);
                sink(&force_text(branch, holder));
            }
        });
        // The old holder is dead on proof: say it once for each holder.
        let sink = self.sink.clone();
        let watched = t.renew + t.poll;
        let told: Mutex<Option<WriterId>> = Mutex::new(None);
        let on_dead: storage_engine::OnDead = Arc::new(move |branch, holder, verdict| {
            let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
            if *told != Some(holder) {
                *told = Some(holder);
                sink(&taken_text(branch, holder, verdict, watched));
            }
        });
        OpenOptions { force_takeover: force, on_wait: Some(on_wait), on_force: Some(on_force), on_dead: Some(on_dead), store_id: None }
    }
}


/// The time that one open waited, for the printer of [`LeaseSetup::on_wait`].
#[derive(Default)]
struct Waited {
    /// The sum of the watches that ended.
    before: Duration,
    /// The time of the last look of this watch.
    watch: Duration,
    /// The whole wait at the last line, if there was one.
    printed: Option<Duration>,
}

/// `system` with the machine id of `file` when `system` has none (see
/// [`crate::host::host_ids_from`]).
pub fn host_ids_from(system: HostIds, file: Option<&Path>, store: &Path, journal_dir: &Path) -> io::Result<HostIds> {
    crate::host::host_ids_from(system, file, store, journal_dir)
}

/// A time for a person: `250 ms`, `32 s`, `15 min`.
pub fn fmt_dur(d: Duration) -> String {
    match d.as_secs() {
        0 => format!("{} ms", d.as_millis()),
        s if s < 120 => format!("{s} s"),
        s => format!("{} min", s.div_ceil(60)),
    }
}

/// A live writer holds the branch (the open found it, and does not wait).
pub fn busy_text(branch: &str) -> String {
    format!("branch {branch} is held by a live writer; use --branch to mount another branch, or stop that mount")
}

/// The open waits for the holder of the branch to renew.
pub fn wait_text(info: &WaitInfo) -> String {
    format!(
        "branch {} is held by writer {}; waiting up to {} for it to renew (waited {}); if that process is dead, use --force-takeover",
        info.branch,
        info.holder,
        fmt_dur(info.most),
        fmt_dur(info.waited)
    )
}

/// `--force-takeover` took the branch from `holder`.
pub fn force_text(branch: &str, holder: WriterId) -> String {
    format!("--force-takeover: taking branch {branch} from writer {holder}; that writer loses the data that no commit has")
}

/// The open takes a branch from a writer that its lease proves dead. `watched`
/// is the time that the record of the branch did not change (a restart).
pub fn taken_text(branch: &str, holder: WriterId, verdict: Verdict, watched: Duration) -> String {
    match verdict {
        Verdict::Restarted => format!("branch {branch} was held by writer {holder}; the machine restarted and no renew came in {}; taking it", fmt_dur(watched)),
        _ => format!("branch {branch} was held by writer {holder}, a process of this kernel that ended (same boot, same journal lock); taking it at once"),
    }
}

/// Another writer took the branch.
pub fn lost_text(branch: &str) -> String {
    format!("lease of branch {branch} lost: another writer took it; new writes fail with EIO; unmount this mount")
}

/// The reply to a `root` or `pin` change that goes to a mount that lost its lease.
pub const LOST_REFUSAL: &str = "the lease of the branch of this mount is lost: another writer took it; a lost mount changes no ref; unmount it";

/// The hold of a tag or a pin mount was lost: the collector may free the
/// commit now.
pub fn hold_lost_text(name: &str) -> String {
    format!("the hold on {name} is lost: reads of data that the collector freed fail with an error; unmount this mount")
}

/// The lease of a seed was lost (R-2 of Phase 49): a collector may have freed
/// the data that it wrote, so the seed publishes nothing.
pub fn seed_lost_text(target: &str) -> String {
    format!("the lease of the seed of {target} is lost: a collector may have freed its data; the seed publishes nothing; run it again")
}

/// A renew failed for another reason; it is tried again.
pub fn renew_failed_text(branch: &str, why: &dyn std::fmt::Display) -> String {
    let mut s = String::new();
    let _ = write!(s, "cannot renew the lease of branch {branch}: {why}; trying again");
    s
}

/// The thread that renews the lease of a mount.
///
/// It holds the front (`Arc<ChunkStore>`) and no other lock of SliceFS: the
/// renew goes to the engine, which has its own locks. It ends at [`stop`]
/// (the unmount joins it before the front gives the lease back), or when the
/// lease is lost.
///
/// [`stop`]: RenewThread::stop
pub struct RenewThread {
    stop: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl RenewThread {
    /// Starts the thread. It renews every `cs.tuning().renew_every()`.
    pub fn start(cs: Arc<ChunkStore>, branch: String, sink: Sink) -> RenewThread {
        // Half of `renew`: the record changes in each watch of `renew + poll`
        // also when a renewal is slow (`Tuning::renew_every`).
        let every = cs.tuning().renew_every();
        Self::spawn(cs, branch, sink, lost_text, every, None)
    }

    /// [`start`](Self::start), and the thread also answers a collector round
    /// that runs (#741): each `cs.tuning().poll` it reads `gc/state`, and after
    /// each new counter of a round that runs it renews at the next two looks
    /// ([`Answer`]). Steps 2 and 7 of a round wait for a change of this lease,
    /// so a round beside this mount then takes about two `poll`, not two
    /// renew times (up to 15 s each). The extra renewals are bounded: two for
    /// each swap of `gc/state` (a live collector swaps it at its steps and at
    /// most each `renew` while it waits); a collector that died swaps it no
    /// more. The read costs one call of the backend each `poll`: a mount of a
    /// store in a folder uses it, a mount of a store at a URL (paid requests)
    /// does not.
    pub fn start_answering(cs: Arc<ChunkStore>, branch: String, sink: Sink) -> RenewThread {
        let (every, poll) = (cs.tuning().renew_every(), cs.tuning().poll);
        Self::spawn(cs, branch, sink, lost_text, every, Some(poll))
    }

    /// The same for the writer of a seed (R-2 of Phase 49): `target` is the
    /// branch or the tag that the seed makes, and a lost lease is told with
    /// [`seed_lost_text`].
    pub fn start_seed(cs: Arc<ChunkStore>, target: String, sink: Sink) -> RenewThread {
        let every = cs.tuning().renew_every();
        Self::spawn(cs, target, sink, seed_lost_text, every, None)
    }

    /// The same for the front of a tag or a pin mount (`ChunkStore::on_reader`):
    /// it renews the hold of the commit, and `name` is the tag. A hold renews
    /// every `Tuning::hold_renew_every` (5 minutes), not as fast as a writer.
    pub fn start_hold(cs: Arc<ChunkStore>, name: String, sink: Sink) -> RenewThread {
        let every = cs.tuning().hold_renew_every();
        Self::spawn(cs, name, sink, hold_lost_text, every, None)
    }

    /// The same for a following mount: each tick renews the hold of every
    /// live view of `following` ([`crate::follow`]). A view whose hold was lost
    /// is told once (`name` is the branch) and is not renewed again; the
    /// thread goes on for the other views.
    pub fn start_views(following: Arc<crate::follow::Following>, name: String, sink: Sink) -> RenewThread {
        let view = following.current();
        // The clock of the store: a test that moves it moves this loop.
        let stop = StopSignal::with_clock(view.front().clock());
        let every = view.front().tuning().hold_renew_every();
        // The thread has its track before the start returns.
        let handle = stop.spawn_loop("lease-renew-views", move |flag| renew_views_loop(&following, &name, every, flag, &*sink)).expect("the renew thread starts");
        RenewThread { stop, handle: Some(handle) }
    }

    fn spawn(cs: Arc<ChunkStore>, branch: String, sink: Sink, lost: fn(&str) -> String, every: Duration, answer: Option<Duration>) -> RenewThread {
        // The clock of the store: a test that moves it moves this loop.
        let stop = StopSignal::with_clock(cs.clock());
        // The thread has its track before the start returns; an early return
        // on a lost lease ends the track.
        let handle = stop.spawn_loop("lease-renew", move |flag| renew_loop(&cs, &branch, every, answer, flag, &*sink, lost)).expect("the renew thread starts");
        RenewThread { stop, handle: Some(handle) }
    }

    /// Ends the thread, and waits for it.
    pub fn stop(mut self) {
        self.end();
    }

    fn end(&mut self) {
        self.stop.stop();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RenewThread {
    fn drop(&mut self) {
        self.end();
    }
}

/// When the renew thread of a mount answers a collector round
/// ([`RenewThread::start_answering`]): at the next two looks after each new
/// counter of `gc/state` of a round that runs. Two, because the first renewal
/// can come just before step 2 of the round lists the leases; step 2 then
/// waits for the second one. A counter that does not change (a collector that
/// waits, or that died with its owner left in `gc/state`) gives no more
/// renewals.
#[derive(Debug, Default)]
struct Answer {
    seen: Option<u64>,
    left: u8,
}

impl Answer {
    /// The look of one tick: `seq` is the counter of the round that runs, or
    /// `None`. True when the thread renews now.
    fn due(&mut self, seq: Option<u64>) -> bool {
        if seq != self.seen {
            self.seen = seq;
            self.left = if seq.is_some() { 2 } else { 0 };
        }
        let due = self.left > 0;
        self.left = self.left.saturating_sub(1);
        due
    }
}

/// Renews every `every`. With `answer`, it also looks each `answer` at
/// `gc/state`, and renews when [`Answer::due`] says so. An error of that look
/// is no reason to renew: the next fixed renewal comes.
fn renew_loop(cs: &ChunkStore, branch: &str, every: Duration, answer: Option<Duration>, stop: &StopSignal, sink: &dyn Fn(&str), lost: fn(&str) -> String) {
    let clock = cs.clock();
    let mut failing = false;
    let mut renewed = clock.now();
    let mut answering = Answer::default();
    loop {
        let left = every.saturating_sub(clock.now().saturating_sub(renewed));
        if stop.wait(answer.map_or(left, |a| left.min(a))) {
            return;
        }
        // The look comes at each tick, also when the fixed renewal is due, so
        // that each new counter is seen.
        let asked = answer.is_some() && cs.collector_seq().is_ok_and(|seq| answering.due(seq));
        if clock.now().saturating_sub(renewed) < every && !asked {
            continue;
        }
        renewed = clock.now();
        match cs.renew() {
            Ok(()) => failing = false,
            // Only a lost lease sets the flag. A backend that fails, or a
            // front that is closed, is not a lost lease: try again.
            Err(_) if cs.is_failed() => {
                sink(&lost(branch));
                return;
            }
            Err(e) => {
                if !failing {
                    sink(&renew_failed_text(branch, &e));
                }
                failing = true;
            }
        }
    }
}

/// The renew loop of a following mount: one renew of each live view at each
/// tick. A view that lost its hold is told once; a view whose renew failed for
/// another reason (a backend that is down) is tried again at the next tick.
fn renew_views_loop(following: &crate::follow::Following, name: &str, every: Duration, stop: &StopSignal, sink: &dyn Fn(&str)) {
    let mut failing = false;
    while !stop.wait(every) {
        let mut failed = false;
        for view in following.views() {
            if view.is_lost() {
                continue;
            }
            let front = view.front();
            match front.renew() {
                Ok(()) => {}
                Err(_) if front.is_failed() => {
                    if view.set_lost() {
                        sink(&hold_lost_text(name));
                    }
                }
                Err(e) => {
                    failed = true;
                    if !failing {
                        sink(&renew_failed_text(name, &e));
                    }
                }
            }
        }
        failing = failed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// CR-02 of the Phase 60 review (#741): the renew thread answers each new
    /// counter of a round two times, and no more while the counter stays (a
    /// collector that waits or died); no round, no answer.
    #[test]
    fn the_answer_to_a_round_is_bounded() {
        let mut a = Answer::default();
        assert!(!a.due(None), "no round");
        assert!(a.due(Some(7)) && a.due(Some(7)), "two answers to a new counter");
        assert!((0..100).all(|_| !a.due(Some(7))), "no more answers while the counter stays");
        assert!(a.due(Some(8)) && a.due(Some(8)) && !a.due(Some(8)), "two answers to the next counter");
        assert!(!a.due(None), "the round ended");
        assert!(a.due(Some(8)), "a new round with the same counter value counts as new");
    }

    #[test]
    fn a_time_reads_in_the_unit_that_fits() {
        assert_eq!(fmt_dur(Duration::from_millis(250)), "250 ms");
        assert_eq!(fmt_dur(Duration::from_secs(32)), "32 s");
        assert_eq!(fmt_dur(Duration::from_secs(119)), "119 s");
        assert_eq!(fmt_dur(Duration::from_secs(15 * 60)), "15 min");
    }

    #[test]
    fn the_texts_name_the_branch() {
        let who = WriterId(0x1234);
        let info = WaitInfo { branch: "b1".into(), holder: who, waited: Duration::from_secs(4), most: Duration::from_secs(32) };
        for text in [busy_text("b1"), wait_text(&info), force_text("b1", who), taken_text("b1", who, Verdict::SameKernel, Duration::ZERO), lost_text("b1"), renew_failed_text("b1", &"x")] {
            assert!(text.contains("b1"), "{text}");
        }
        assert!(wait_text(&info).contains("waiting up to 32 s for it to renew (waited 4 s)"));
        assert!(wait_text(&info).ends_with("use --force-takeover"));
        assert!(busy_text("b1").contains("use --branch"));
    }

    const MACHINE: &[u8] = b"0123456789abcdef0123456789abcdef\n";

    fn ids(machine: bool) -> HostIds {
        HostIds::new(machine.then_some([0x77; 16]), Some([0x88; 16]))
    }

    /// A store with a journal folder inside, and a file outside both.
    struct Place {
        _dir: tempfile::TempDir,
        store: PathBuf,
        local: PathBuf,
        outside: PathBuf,
    }

    fn place(content: &[u8]) -> Place {
        let dir = tempfile::tempdir().unwrap();
        let (store, outside) = (dir.path().join("store"), dir.path().join("etc"));
        std::fs::create_dir_all(store.join("local")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id"), content).unwrap();
        Place { local: store.join("local"), store, outside: outside.join("id"), _dir: dir }
    }

    #[test]
    fn the_system_machine_id_wins() {
        let p = place(MACHINE);
        let got = host_ids_from(ids(true), Some(&p.outside), &p.store, &p.local).unwrap();
        assert!(got == ids(true));
    }

    #[test]
    fn the_configured_id_is_used_when_the_system_has_none() {
        let p = place(MACHINE);
        let got = host_ids_from(ids(false), Some(&p.outside), &p.store, &p.local).unwrap();
        assert!(got == ids(false).with_machine(HostIds::parse_machine(MACHINE).unwrap()));
        // No file: the system ids as they are.
        assert!(host_ids_from(ids(false), None, &p.store, &p.local).unwrap() == ids(false));
    }

    #[test]
    fn a_machine_id_file_in_the_store_is_refused() {
        let p = place(MACHINE);
        let inside = p.store.join("machine-id");
        std::fs::write(&inside, MACHINE).unwrap();
        let e = host_ids_from(ids(false), Some(&inside), &p.store, &p.local).unwrap_err().to_string();
        assert!(e.contains(&inside.display().to_string()) && e.contains("outside both"), "{e}");
        assert!(!e.contains("0123456789abcdef"), "the content is in the error");
    }

    #[test]
    fn a_machine_id_file_in_the_journal_folder_is_refused() {
        let p = place(MACHINE);
        // A journal folder that is not in the store, and one that is not there yet.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("journal")).unwrap();
        for journal in [dir.path().join("journal"), dir.path().join("not-there-yet")] {
            let inside = journal.join("id");
            if journal.exists() {
                std::fs::write(&inside, MACHINE).unwrap();
            }
            let e = host_ids_from(ids(false), Some(&inside), &p.store, &journal).unwrap_err().to_string();
            assert!(e.contains("inside the store or its journal folder"), "{e}");
        }
    }

    #[test]
    fn a_symlink_to_a_file_in_the_store_is_refused() {
        let p = place(MACHINE);
        let inside = p.store.join("machine-id");
        std::fs::write(&inside, MACHINE).unwrap();
        let link = p.outside.with_file_name("link");
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        let e = host_ids_from(ids(false), Some(&link), &p.store, &p.local).unwrap_err().to_string();
        assert!(e.contains("inside the store or its journal folder"), "{e}");
    }

    #[test]
    fn a_malformed_machine_id_file_is_refused() {
        let secret = "uninitialized-but-secret";
        for content in ["", "uninitialized\n", "00000000000000000000000000000000\n", "0123456789abcdef0123456789abcde\n", "zz23456789abcdef0123456789abcdef\n", secret] {
            let p = place(content.as_bytes());
            // Also when the system id wins: a bad setting is never hidden.
            for system in [ids(false), ids(true)] {
                let e = host_ids_from(system, Some(&p.outside), &p.store, &p.local).unwrap_err().to_string();
                assert!(e.contains(&p.outside.display().to_string()) && e.contains("does not hold 32 hex digits"), "{e}");
                assert!(!e.contains(secret) && !e.contains("0123456789abcdef"), "the content is in the error");
            }
        }
        // A file that is not there.
        let p = place(MACHINE);
        let e = host_ids_from(ids(false), Some(&p.outside.with_file_name("missing")), &p.store, &p.local).unwrap_err().to_string();
        assert!(e.contains("cannot be read"), "{e}");
    }

    #[test]
    fn a_dead_holder_is_told_once_with_the_branch_and_the_writer() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&lines);
        let setup = LeaseSetup { sink: Arc::new(move |l| log.lock().unwrap().push(l.to_string())), ..LeaseSetup::default() };
        let on_dead = setup.open_options(false, &Tuning::default()).on_dead.expect("a printer");
        on_dead("b", WriterId(1), Verdict::SameKernel);
        on_dead("b", WriterId(1), Verdict::SameKernel);
        assert_eq!(lines.lock().unwrap().len(), 1);
        let text = lines.lock().unwrap()[0].clone();
        assert!(text.starts_with("branch b was held by writer "), "{text}");
        assert!(text.ends_with("taking it at once"), "{text}");
        on_dead("b", WriterId(2), Verdict::Restarted);
        let text = lines.lock().unwrap()[1].clone();
        assert!(text.contains("the machine restarted"), "{text}");
        assert!(text.contains("no renew came in 32 s"), "{text}");
    }

    #[test]
    fn a_forced_open_says_it_once_for_each_holder() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&lines);
        let setup = LeaseSetup { sink: Arc::new(move |l| log.lock().unwrap().push(l.to_string())), ..LeaseSetup::default() };
        let opts = setup.open_options(true, &Tuning::default());
        assert!(opts.force_takeover);
        let on_force = opts.on_force.expect("a printer");
        // The same holder again: the swap of the open lost a race and tried again.
        on_force("b", WriterId(1));
        on_force("b", WriterId(1));
        assert_eq!(lines.lock().unwrap().len(), 1);
        on_force("b", WriterId(2));
        assert_eq!(lines.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_wait_prints_at_once_and_then_once_for_each_period() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&lines);
        let setup = LeaseSetup { print_every: Duration::from_millis(80), sink: Arc::new(move |l| log.lock().unwrap().push(l.to_string())) };
        let opts = setup.open_options(false, &Tuning::default());
        let on_wait = opts.on_wait.expect("a printer");
        let info = |ms| WaitInfo { branch: "b".into(), holder: WriterId(1), waited: Duration::from_millis(ms), most: Duration::from_secs(1) };
        on_wait(info(1));
        on_wait(info(2));
        assert_eq!(lines.lock().unwrap().len(), 1, "the second look is inside the period");
        // The period is on the time that the open waited (the engine clock),
        // not on real time: a look past the period prints at once.
        on_wait(info(81));
        assert_eq!(lines.lock().unwrap().len(), 2, "the third look is past the period of the first line");
        assert!(!opts.force_takeover);
    }

    /// One open can watch again from zero (a swap that lost a race, or the
    /// watch of `expire` after the watch of a restart): the time of the
    /// printer counts on over the new watch, so the lines stay one for each
    /// period of the whole wait.
    #[test]
    fn a_wait_that_watches_again_prints_once_for_each_period() {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = Arc::clone(&lines);
        let setup = LeaseSetup { print_every: Duration::from_millis(80), sink: Arc::new(move |l| log.lock().unwrap().push(l.to_string())) };
        let on_wait = setup.open_options(false, &Tuning::default()).on_wait.expect("a printer");
        let info = |ms| WaitInfo { branch: "b".into(), holder: WriterId(1), waited: Duration::from_millis(ms), most: Duration::from_secs(1) };
        on_wait(info(1));
        on_wait(info(81));
        assert_eq!(lines.lock().unwrap().len(), 2);
        // The watch starts again: 81 + 5 ms of the whole wait, inside the period.
        on_wait(info(5));
        assert_eq!(lines.lock().unwrap().len(), 2, "a new watch inside the period prints no line");
        // 81 + 80 ms: one period after the second line.
        on_wait(info(80));
        assert_eq!(lines.lock().unwrap().len(), 3, "the whole wait is one period past the second line");
    }
}
