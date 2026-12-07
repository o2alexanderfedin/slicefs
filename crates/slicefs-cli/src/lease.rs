//! The lease of the branch of a writable mount: how it is kept, and what the
//! user reads when it is busy, waited for, forced or lost.
//!
//! - [`RenewThread`] renews the lease every `Tuning::renew`, from a thread that
//!   holds no SliceFS lock. When another writer has taken the branch, the front
//!   is failed (`ChunkStore::is_failed`): every later write and commit is an
//!   error (EIO), reads of committed data go on. The thread prints one line
//!   that names the branch.
//! - [`LeaseSetup::open_options`] gives the open of the branch its progress
//!   printer (one line at most every [`PRINT_EVERY`]) and the line of
//!   `--force-takeover`.
//! - The texts are functions, so a test reads the same words as a user.
//!
//! The times of the lease are the ones of the engine `Tuning`. A test gives
//! shorter ones with [`LeaseTimes`] (`StartArgs::lease`); a mount takes the
//! defaults.

use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

/// Times of the lease that a test sets (`Tuning::{renew, poll, expire}`).
#[derive(Debug, Clone, Copy)]
pub struct LeaseTimes {
    pub renew: Duration,
    pub poll: Duration,
    pub expire: Duration,
}

impl LeaseTimes {
    /// Sets the three times of `t`.
    pub fn apply(&self, t: &mut Tuning) {
        t.renew = self.renew;
        t.poll = self.poll;
        t.expire = self.expire;
    }
}

/// How the lease of one open is told and timed. `Default` is what a mount
/// uses: the times of the engine, one line per [`PRINT_EVERY`], on `stderr`.
#[derive(Clone)]
pub struct LeaseSetup {
    /// Other times than the defaults of the engine (a test).
    pub times: Option<LeaseTimes>,
    /// The most often that a wait prints a line.
    pub print_every: Duration,
    /// Where the lines go.
    pub sink: Sink,
    /// The ids that stand for the system ids (a test; `None`: the system's).
    #[doc(hidden)]
    pub host_ids: Option<HostIds>,
    /// The file that stands for `--machine-id-file` (a test; `None`: the option
    /// or the variable). Its place and its form are checked as the option's.
    #[doc(hidden)]
    pub machine_id_file: Option<PathBuf>,
}

impl Default for LeaseSetup {
    fn default() -> Self {
        LeaseSetup { times: None, print_every: PRINT_EVERY, sink: stderr_sink(), host_ids: None, machine_id_file: None }
    }
}

impl std::fmt::Debug for LeaseSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeaseSetup").field("times", &self.times).field("print_every", &self.print_every).finish_non_exhaustive()
    }
}

impl LeaseSetup {
    /// Applies the times of this setup to the tuning of a store.
    pub fn apply(&self, t: &mut Tuning) {
        if let Some(times) = &self.times {
            times.apply(t);
        }
    }

    /// The options of the open of a branch: the printer of a wait and, with
    /// `force`, the takeover at once and the line that says it.
    pub fn open_options(&self, force: bool) -> OpenOptions {
        let (sink, every) = (self.sink.clone(), self.print_every);
        let last: Mutex<Option<Instant>> = Mutex::new(None);
        let on_wait: storage_engine::OnWait = Arc::new(move |info: WaitInfo| {
            let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
            if last.is_none_or(|at| at.elapsed() >= every) {
                *last = Some(Instant::now());
                sink(&wait_text(&info));
            }
        });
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
        let watched = self.times.map_or_else(|| Tuning::default().renew + Tuning::default().poll, |t| t.renew + t.poll);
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

/// The ids of this host for the proof of a lease: the system ids, and the
/// machine id from the configured file when the system has none (see
/// [`host_ids_from`]).
pub fn host_ids(store: &Path, journal_dir: &Path) -> io::Result<HostIds> {
    host_ids_from(HostIds::system(), crate::host::machine_id_file().as_deref(), store, journal_dir)
}

/// `system` with the machine id of `file` when `system` has none. A named file
/// is checked first, also when the system id wins: it must be outside the
/// store and outside the journal folder (canonical paths), and it must hold 32
/// hex digits. A bad file is an error that names its path and never its
/// content.
pub fn host_ids_from(system: HostIds, file: Option<&Path>, store: &Path, journal_dir: &Path) -> io::Result<HostIds> {
    let Some(file) = file else { return Ok(system) };
    let place = canonical(file);
    if place.starts_with(canonical(store)) || place.starts_with(canonical(journal_dir)) {
        return Err(io::Error::other(format!(
            "the machine id file {} is inside the store or its journal folder; a copy of that folder would carry the id; put the file outside both",
            file.display()
        )));
    }
    let text = storage_engine::liveness::read_small(file).ok_or_else(|| io::Error::other(format!("the machine id file {} cannot be read", file.display())))?;
    let id = HostIds::parse_machine(&text).ok_or_else(|| io::Error::other(format!("the machine id file {} does not hold 32 hex digits", file.display())))?;
    Ok(if system.has_machine() { system } else { system.with_machine(id) })
}

/// The path with its symlinks resolved. A part of the path that is not there
/// yet is kept as it is, after the canonical form of the nearest part that is.
fn canonical(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut rest = Vec::new();
    let mut at = abs.as_path();
    loop {
        if let Ok(c) = at.canonicalize() {
            return rest.iter().rev().fold(c, |p, name| p.join(name));
        }
        match (at.parent(), at.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                at = parent;
            }
            _ => return abs,
        }
    }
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
        Self::spawn(cs, branch, sink, lost_text)
    }

    /// The same for the front of a tag or a pin mount (`ChunkStore::on_reader`):
    /// it renews the hold of the commit, and `name` is the tag.
    pub fn start_hold(cs: Arc<ChunkStore>, name: String, sink: Sink) -> RenewThread {
        Self::spawn(cs, name, sink, hold_lost_text)
    }

    /// The same for a following mount: each tick renews the hold of every
    /// live view of `following` ([`crate::follow`]). A view whose hold was lost
    /// is told once (`name` is the branch) and is not renewed again; the
    /// thread goes on for the other views.
    pub fn start_views(following: Arc<crate::follow::Following>, name: String, sink: Sink) -> RenewThread {
        let stop = StopSignal::new();
        let flag = Arc::clone(&stop);
        let every = following.current().front().tuning().renew;
        let handle = std::thread::Builder::new()
            .name("lease-renew".into())
            .spawn(move || renew_views_loop(&following, &name, every, &flag, &*sink))
            .expect("the renew thread starts");
        RenewThread { stop, handle: Some(handle) }
    }

    fn spawn(cs: Arc<ChunkStore>, branch: String, sink: Sink, lost: fn(&str) -> String) -> RenewThread {
        let stop = StopSignal::new();
        let flag = Arc::clone(&stop);
        // Half of `renew`: the record changes in each watch of `renew + poll`
        // also when a renewal is slow (`Tuning::renew_every`).
        let every = cs.tuning().renew_every();
        let handle = std::thread::Builder::new()
            .name("lease-renew".into())
            .spawn(move || renew_loop(&cs, &branch, every, &flag, &*sink, lost))
            .expect("the renew thread starts");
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

fn renew_loop(cs: &ChunkStore, branch: &str, every: Duration, stop: &StopSignal, sink: &dyn Fn(&str), lost: fn(&str) -> String) {
    let mut failing = false;
    while !stop.wait(every) {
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
        let on_dead = setup.open_options(false).on_dead.expect("a printer");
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
        let opts = setup.open_options(true);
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
        let setup = LeaseSetup { print_every: Duration::from_millis(80), sink: Arc::new(move |l| log.lock().unwrap().push(l.to_string())), ..LeaseSetup::default() };
        let opts = setup.open_options(false);
        let on_wait = opts.on_wait.expect("a printer");
        let info = |ms| WaitInfo { branch: "b".into(), holder: WriterId(1), waited: Duration::from_millis(ms), most: Duration::from_secs(1) };
        on_wait(info(1));
        on_wait(info(2));
        assert_eq!(lines.lock().unwrap().len(), 1, "the second look is inside the period");
        std::thread::sleep(Duration::from_millis(120));
        on_wait(info(3));
        assert_eq!(lines.lock().unwrap().len(), 2);
        assert!(!opts.force_takeover);
    }
}
